//! Installing next to what's on a disk: into free space, or into space that Windows gives up.

use crate::disk::{Disk, MIN_SIZE, Part};
use std::process::Command;

pub const MIB: u64 = 1 << 20;
const GB: u64 = 1_000_000_000;
/// What Windows keeps on top of what it uses, for its updates and files.
const WINDOWS_SPARE: u64 = 20 * GB;

/// One way to put Adamite next to what's there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Beside {
    /// The NTFS partition that gets smaller, and its new size. None if the space is free already.
    pub shrink: Option<(u32, u64)>,
    /// Where Adamite's partition goes, in bytes. Both are whole MiB.
    pub start: u64,
    pub size: u64,
    /// The EFI partition, which Windows and Adamite share.
    pub esp: u32,
}

/// The way with the most room for Adamite. `ntfs_min` says how small an NTFS partition can get, and runs
/// only if there isn't enough free space. `sized` makes it smaller.
pub fn room(disk: &Disk, ntfs_min: impl Fn(u32) -> Result<u64, String>) -> Result<Beside, String> {
    let esp = esp(disk)?;
    let mut parts: Vec<&Part> = disk.parts.iter().collect();
    parts.sort_by_key(|p| p.start);
    let end = down(disk.size.saturating_sub(MIB));
    // The free space after each partition, up to the next one or the end.
    let free_after = |i: usize| {
        let from = up(parts[i].start + parts[i].size);
        let to = parts.get(i + 1).map_or(end, |next| down(next.start));
        (from, to.saturating_sub(from))
    };

    let mut free: Vec<(u64, u64)> = (0..parts.len()).map(free_after).collect();
    free.push((
        MIB,
        parts
            .first()
            .map_or(end, |p| down(p.start))
            .saturating_sub(MIB),
    ));
    if let Some(&(start, size)) = free
        .iter()
        .filter(|(_, size)| *size >= MIN_SIZE)
        .max_by_key(|f| f.1)
    {
        return Ok(Beside {
            shrink: None,
            start,
            size,
            esp,
        });
    }

    // Windows' own partition is the largest of its data partitions. Its recovery partition is NTFS too.
    let Some(i) = (0..parts.len())
        .filter(|&i| parts[i].kind == "Microsoft basic data")
        .max_by_key(|&i| parts[i].size)
    else {
        return Err("There's not enough free space, and no Windows to make smaller.".into());
    };
    match parts[i].fstype.as_str() {
        "ntfs" => {}
        "BitLocker" => {
            return Err(
                "Windows uses BitLocker, so it can't be made smaller. Turn off BitLocker or \
                        device encryption in Windows first."
                    .into(),
            );
        }
        _ => return Err("There's not enough free space, and no Windows to make smaller.".into()),
    }
    let windows = parts[i];
    let keeps = up(ntfs_min(windows.number)? + WINDOWS_SPARE);
    let (_, after) = free_after(i);
    let until = up(windows.start + windows.size) + after;
    let room = until.saturating_sub(windows.start + keeps);
    if room < MIN_SIZE {
        return Err(format!(
            "There isn't enough room next to Windows. Adamite needs {} GB, and Windows has to keep {} GB.",
            MIN_SIZE / GB,
            keeps / GB
        ));
    }
    Ok(sized(
        disk,
        &Beside {
            shrink: Some((windows.number, 0)),
            start: until - room,
            size: room,
            esp,
        },
        room,
    ))
}

/// The same way with less room for Adamite. Its partition stays at the end of the room, and Windows, or
/// the free space, keeps the rest.
pub fn sized(disk: &Disk, max: &Beside, size: u64) -> Beside {
    let until = max.start + max.size;
    let size = size.clamp(MIN_SIZE, max.size);
    let Some((number, _)) = max.shrink else {
        return Beside {
            size: down(size),
            ..max.clone()
        };
    };
    let start = down(until - size);
    let windows = disk.parts.iter().find(|p| p.number == number);
    let shrink = windows
        .filter(|w| start < up(w.start + w.size))
        .map(|w| (number, start - w.start));
    Beside {
        shrink,
        start,
        size: until - start,
        esp: max.esp,
    }
}

fn esp(disk: &Disk) -> Result<u32, String> {
    disk.parts
        .iter()
        .find(|p| p.kind == "EFI System")
        .map(|p| p.number)
        .ok_or_else(|| "There's no EFI partition on this disk to start Adamite from.".into())
}

/// How small an NTFS partition can get. Fails if Windows didn't shut down fully, or has to check it first.
pub fn ntfs_min(partition: &str) -> Result<u64, String> {
    let out = Command::new("ntfsresize")
        .args(["--info", partition])
        .env("LC_ALL", "C.UTF-8")
        .output()
        .map_err(|e| format!("ntfsresize: {e}"))?;
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    parse_min(&said).ok_or_else(|| why_not(&said))
}

fn parse_min(said: &str) -> Option<u64> {
    let rest = said.split("You might resize at ").nth(1)?;
    rest.split(' ').next()?.parse().ok()
}

/// ntfsresize's reasons, in words for someone who only knows Windows.
pub fn why_not(said: &str) -> String {
    if said.contains("hibernat") || said.contains("Windows cache") {
        "Windows didn't shut down fully. Start Windows, hold Shift while you choose Shut down, and try again."
            .into()
    } else if said.contains("chkdsk") || said.contains("scheduled for check") {
        "Windows has to check its disk first. Start Windows and restart it once, then shut it down while \
         holding Shift, and try again."
            .into()
    } else {
        "Windows' partition can't be made smaller.".into()
    }
}

fn up(bytes: u64) -> u64 {
    bytes.div_ceil(MIB) * MIB
}

fn down(bytes: u64) -> u64 {
    bytes / MIB * MIB
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::disk::Kind;

    fn part(number: u32, start_mib: u64, size_mib: u64, fstype: &str, kind: &str) -> Part {
        Part {
            number,
            start: start_mib * MIB,
            size: size_mib * MIB,
            fstype: fstype.into(),
            kind: kind.into(),
            label: String::new(),
        }
    }

    /// Windows 11 as it comes: EFI, reserved, C: and recovery at the end.
    fn windows(disk_gb: u64, c_mib: u64) -> Disk {
        let size = disk_gb * GB;
        let recovery = size / MIB - 1 - 1024;
        Disk {
            seq: 1,
            size,
            model: String::new(),
            serial: String::new(),
            kind: Kind::Internal,
            partitions: 4,
            windows: true,
            parts: vec![
                part(1, 1, 100, "vfat", "EFI System"),
                part(2, 101, 16, "", "Microsoft reserved"),
                part(3, 117, c_mib, "ntfs", "Microsoft basic data"),
                part(4, recovery, 1024, "ntfs", "Windows recovery environment"),
            ],
        }
    }

    #[test]
    fn makes_windows_smaller() {
        let disk = windows(512, 512 * GB / MIB - 117 - 1 - 1024);
        let max = room(&disk, |n| {
            assert_eq!(n, 3);
            Ok(60 * GB)
        })
        .unwrap();
        assert_eq!(max.size / GB, 430);
        let ways: Vec<Beside> = [1, 32, 128, 430, 999]
            .map(|gb| sized(&disk, &max, gb * GB))
            .into();
        let sizes: Vec<u64> = ways.iter().map(|w| w.size / GB).collect();
        assert_eq!(
            sizes,
            [32, 32, 128, 430, 430],
            "never less than 32 GB or more than there's room for"
        );
        let c = &disk.parts[2];
        for way in &ways {
            let (number, keeps) = way.shrink.unwrap();
            assert_eq!((number, way.esp), (3, 1));
            assert!(keeps >= 80 * GB, "Windows keeps what it uses and more");
            assert_eq!(
                c.start + keeps,
                way.start,
                "Adamite starts where Windows ends"
            );
            assert_eq!(
                way.start + way.size,
                disk.parts[3].start,
                "and ends where recovery starts"
            );
            assert_eq!((way.start % MIB, way.size % MIB), (0, 0));
        }
    }

    #[test]
    fn uses_free_space_without_asking_windows() {
        // C: left 200 GB free.
        let disk = windows(512, 250 * GB / MIB);
        let max = room(&disk, |_| panic!("no need to look at Windows")).unwrap();
        assert_eq!(max.shrink, None);
        assert_eq!(max.start, disk.parts[2].start + disk.parts[2].size);
        assert!(max.size > 200 * GB);
        let less = sized(&disk, &max, 64 * GB);
        assert_eq!(
            (less.start, less.size / MIB),
            (max.start, 64 * GB / MIB),
            "the rest stays free"
        );
    }

    #[test]
    fn says_why_not() {
        let mut full = windows(128, 128 * GB / MIB - 117 - 1 - 1024);
        let err = room(&full, |_| Ok(100 * GB)).unwrap_err();
        assert!(err.contains("Windows has to keep 120 GB"), "{err}");
        assert!(
            room(&full, |_| Err(why_not(
                "Windows is hibernated, refused to mount."
            )))
            .unwrap_err()
            .contains("Shift")
        );
        full.parts[2].fstype = "BitLocker".into();
        assert!(
            room(&full, |_| unreachable!())
                .unwrap_err()
                .contains("BitLocker")
        );
        full.parts.remove(0);
        assert!(room(&full, |_| unreachable!()).unwrap_err().contains("EFI"));
    }

    #[test]
    fn reads_ntfsresize() {
        let said = "Space in use       : 12 MB (0.5%)\nYou might resize at 11264000 bytes or 12 MB (freeing 2136 MB).\n";
        assert_eq!(parse_min(said), Some(11_264_000));
        assert_eq!(parse_min("ERROR: Volume is scheduled for check."), None);
        assert!(why_not("Run chkdsk /f and please try again").contains("check its disk"));
    }
}
