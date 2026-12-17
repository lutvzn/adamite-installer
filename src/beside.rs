//! Installing next to what's on a disk: into free space, or into space that Windows gives up.

use crate::disk::{Disk, MIN_SIZE, Part};
use crate::{editor, luks};
use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const MIB: u64 = 1 << 20;
const GB: u64 = 1_000_000_000;
/// What the other system keeps on top of what it uses, for its updates and files.
const SPARE: u64 = 20 * GB;

/// One way to put Adamite next to what's there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Beside {
    /// The partition that gets smaller, and its new size. None if the space is free already.
    pub shrink: Option<(u32, u64)>,
    /// Where Adamite's partition goes, in bytes. Both are whole MiB.
    pub start: u64,
    pub size: u64,
    /// The EFI partition, which Windows and Adamite share.
    pub esp: u32,
    /// What gets smaller, such as "Windows" or "Ubuntu 24.04 LTS". None in free space.
    pub next_to: Option<String>,
}

/// The ways with the most room for Adamite: in free space if there's enough, or else next to Windows and
/// each Linux that can get smaller. `min` says how small a partition can get, and `os` what Linux is on
/// it. Both run only if there isn't enough free space. `sized` gives Adamite less room.
pub fn rooms(
    disk: &Disk,
    min: impl Fn(&Part) -> Result<u64, String>,
    os: impl Fn(&Part) -> Option<String>,
) -> Result<Vec<Beside>, String> {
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
        return Ok(vec![Beside {
            shrink: None,
            start,
            size,
            esp,
            next_to: None,
        }]);
    }

    // Windows' own partition is the largest of its data partitions. Its recovery partition is NTFS too.
    let windows = (0..parts.len())
        .filter(|&i| parts[i].kind == "Microsoft basic data")
        .max_by_key(|&i| parts[i].size);
    let mut why = None;
    let mut found: Vec<(usize, String)> = Vec::new();
    match windows.map(|i| (i, parts[i].fstype.as_str())) {
        Some((i, "ntfs")) => found.push((i, "Windows".into())),
        Some((_, "BitLocker")) => {
            why = Some(
                "Windows uses BitLocker, so it can't be made smaller. Turn off BitLocker or device \
                 encryption in Windows first."
                    .to_owned(),
            );
        }
        _ => {}
    }
    for (i, part) in parts.iter().enumerate() {
        if matches!(part.fstype.as_str(), "ext4" | "btrfs" | "crypto_LUKS")
            && part.size > MIN_SIZE
            && let Some(name) = os(part)
        {
            found.push((i, name));
        }
    }
    let mut ways = Vec::new();
    for (i, name) in found {
        let other = parts[i];
        let keeps = match min(other) {
            Ok(min) => up(min + SPARE),
            Err(e) => {
                why.get_or_insert(e);
                continue;
            }
        };
        let (_, after) = free_after(i);
        let until = up(other.start + other.size) + after;
        let room = until.saturating_sub(other.start + keeps);
        if room < MIN_SIZE {
            why.get_or_insert(format!(
                "There isn't enough room next to {name}. Adamite needs {} GB, and {name} has to keep {} GB.",
                MIN_SIZE / GB,
                keeps / GB
            ));
            continue;
        }
        let max = Beside {
            shrink: Some((other.number, 0)),
            start: until - room,
            size: room,
            esp,
            next_to: Some(name),
        };
        ways.push(sized(disk, &max, room));
    }
    if ways.is_empty() {
        return Err(why.unwrap_or_else(|| {
            "There's not enough free space, and no Windows or Linux to make smaller.".into()
        }));
    }
    Ok(ways)
}

/// `rooms` on a real disk. Encrypted partitions are looked into if `unlocked` has their passphrase, by
/// their path.
pub fn look(disk: &Disk, unlocked: &HashMap<String, String>) -> Result<Vec<Beside>, String> {
    let inside = |p: &Part| {
        let part = disk.partition(p.number);
        let pass = unlocked.get(&part).filter(|_| p.fstype == "crypto_LUKS");
        (part, pass)
    };
    rooms(
        disk,
        |p| match inside(p) {
            (part, Some(pass)) => {
                let (opened, fstype, header) = luks::look(&part, pass)?;
                let min = editor::min_size(&opened, &fstype);
                luks::close();
                Ok(min? + header)
            }
            (part, None) => editor::min_size(&part, &p.fstype),
        },
        |p| match inside(p) {
            (part, Some(pass)) => {
                let (opened, fstype, _) = luks::look(&part, pass).ok()?;
                let name = os_name(&opened, &fstype);
                luks::close();
                name
            }
            (_, None) if p.fstype == "crypto_LUKS" => None,
            (part, None) => os_name(&part, &p.fstype),
        },
    )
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
        next_to: max.next_to.clone(),
    }
}

/// The name of the Linux on a partition, from its os-release. Btrfs puts it in a subvolume, such as
/// Ubuntu's @ or Fedora's root.
pub fn os_name(partition: &str, fstype: &str) -> Option<String> {
    let dir = "/run/adamite-look-os";
    std::fs::create_dir_all(dir).ok()?;
    // Read only, and without replaying the journal, so nothing on it changes.
    let options = if fstype == "btrfs" {
        "ro,subvolid=5"
    } else {
        "ro,noload"
    };
    let mounted = Command::new("mount")
        .args(["-o", options, partition, dir])
        .status()
        .ok()?
        .success();
    if !mounted {
        return None;
    }
    // Where a system's / can be: the filesystem itself, or one of its btrfs subvolumes.
    let mut roots = Vec::new();
    for root in ["", "@", "root", "@root"] {
        let root = format!("{dir}/{root}");
        // Fedora Atomic systems, such as Bazzite or Anatase, are in ostree's deployments.
        for stateroot in subdirs(&format!("{root}/ostree/deploy")) {
            roots.extend(subdirs(&format!("{stateroot}/deploy")));
        }
        // openSUSE's is a snapshot.
        roots.extend(
            subdirs(&format!("{root}/.snapshots"))
                .into_iter()
                .map(|s| format!("{s}/snapshot")),
        );
        roots.push(root);
    }
    let said = roots.iter().find_map(|root| {
        ["etc/os-release", "usr/lib/os-release"]
            .iter()
            .find_map(|f| parse_os_release(&read_inside(Path::new(root), f)?))
    });
    let _ = Command::new("umount").arg(dir).status();
    said
}

/// Reads a file of a mounted system, and follows its links as that system would: an absolute one from its
/// own /. NixOS's os-release is such a link, into /nix/store.
fn read_inside(root: &Path, path: &str) -> Option<String> {
    let mut done = PathBuf::new();
    let mut todo: Vec<OsString> = Path::new(path).iter().rev().map(Into::into).collect();
    let mut links = 0;
    while let Some(part) = todo.pop() {
        match part.to_str() {
            Some("/" | "." | "") => continue,
            Some("..") => {
                done.pop();
                continue;
            }
            _ => {}
        }
        let next = done.join(&part);
        let Ok(target) = std::fs::read_link(root.join(&next)) else {
            done = next;
            continue;
        };
        links += 1;
        if links > 40 {
            return None;
        }
        if target.is_absolute() {
            done = PathBuf::new();
        }
        todo.extend(target.iter().rev().map(Into::into));
    }
    std::fs::read_to_string(root.join(done)).ok()
}

fn subdirs(dir: &str) -> Vec<String> {
    let mut found: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().is_dir())
        .map(|e| e.path().to_string_lossy().into_owned())
        .collect();
    found.sort();
    found
}

fn parse_os_release(text: &str) -> Option<String> {
    let value = |key: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(key)?.strip_prefix('='))
            .map(|v| v.trim().trim_matches(['"', '\'']).to_owned())
            .filter(|v| !v.is_empty())
    };
    value("PRETTY_NAME").or_else(|| value("NAME"))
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
        let max = rooms(
            &disk,
            |p| {
                assert_eq!(p.number, 3);
                Ok(60 * GB)
            },
            |_| None,
        )
        .unwrap()
        .remove(0);
        assert_eq!(max.next_to.as_deref(), Some("Windows"));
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
        let max = rooms(&disk, |_| panic!("no need to look at Windows"), |_| None)
            .unwrap()
            .remove(0);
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
    fn finds_linux_next_to_windows() {
        // A Windows that uses most of its partition, and Ubuntu in ext4 after it.
        let mut disk = windows(512, 200 * GB / MIB);
        disk.parts[3] = Part {
            number: 4,
            start: disk.parts[2].start + disk.parts[2].size,
            size: 300 * GB,
            fstype: "ext4".into(),
            kind: "Linux filesystem".into(),
            label: String::new(),
        };
        let ways = rooms(
            &disk,
            |p| Ok(if p.number == 3 { 190 * GB } else { 50 * GB }),
            |p| (p.number == 4).then(|| "Ubuntu 24.04 LTS".to_owned()),
        )
        .unwrap();
        assert_eq!(ways.len(), 1, "Windows has no room to spare: {ways:?}");
        let ubuntu = &ways[0];
        assert_eq!(ubuntu.next_to.as_deref(), Some("Ubuntu 24.04 LTS"));
        let (number, keeps) = ubuntu.shrink.unwrap();
        assert_eq!((number, keeps), (4, up(70 * GB)));
        assert_eq!(disk.parts[3].start + keeps, ubuntu.start);
        // Encrypted, as Anatase is: a way only once it's unlocked, which `os` says.
        disk.parts[3].fstype = "crypto_LUKS".into();
        let locked = rooms(&disk, |_| Ok(190 * GB), |_| None);
        assert!(locked.is_err(), "{locked:?}");
        let unlocked = rooms(
            &disk,
            |p| Ok(if p.number == 3 { 190 * GB } else { 50 * GB }),
            |p| (p.number == 4).then(|| "Anatase".to_owned()),
        )
        .unwrap();
        assert_eq!(unlocked[0].next_to.as_deref(), Some("Anatase"));
    }

    #[test]
    fn follows_links_inside() {
        use std::os::unix::fs::symlink;
        let root = std::env::temp_dir().join(format!("adamite-nixos-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("etc")).unwrap();
        std::fs::create_dir_all(root.join("nix/store/abc-etc/etc")).unwrap();
        std::fs::write(
            root.join("nix/store/abc-etc/etc/os-release"),
            "NAME=NixOS\n",
        )
        .unwrap();
        // As NixOS has them: both links absolute, the second one in the middle of the path.
        symlink("/nix/store/abc-etc/etc", root.join("etc/static")).unwrap();
        symlink("/etc/static/os-release", root.join("etc/os-release")).unwrap();
        symlink("../etc/os-release", root.join("nix/up")).unwrap();
        assert_eq!(
            read_inside(&root, "etc/os-release").as_deref(),
            Some("NAME=NixOS\n")
        );
        assert_eq!(
            read_inside(&root, "nix/up").as_deref(),
            Some("NAME=NixOS\n")
        );
        symlink("loop", root.join("loop")).unwrap();
        assert_eq!(read_inside(&root, "loop"), None);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn reads_os_release() {
        assert_eq!(
            parse_os_release("NAME=\"Arch Linux\"\nPRETTY_NAME=\"Arch Linux\"\n").as_deref(),
            Some("Arch Linux")
        );
        assert_eq!(parse_os_release("NAME=Fedora\n").as_deref(), Some("Fedora"));
        assert_eq!(parse_os_release("ID=x\n"), None);
    }

    #[test]
    fn says_why_not() {
        let mut full = windows(128, 128 * GB / MIB - 117 - 1 - 1024);
        let err = rooms(&full, |_| Ok(100 * GB), |_| None).unwrap_err();
        assert!(err.contains("Windows has to keep 120 GB"), "{err}");
        assert!(
            rooms(
                &full,
                |_| Err(why_not("Windows is hibernated, refused to mount.")),
                |_| None
            )
            .unwrap_err()
            .contains("Shift")
        );
        full.parts[2].fstype = "BitLocker".into();
        assert!(
            rooms(&full, |_| unreachable!(), |_| None)
                .unwrap_err()
                .contains("BitLocker")
        );
        full.parts.remove(0);
        assert!(
            rooms(&full, |_| unreachable!(), |_| None)
                .unwrap_err()
                .contains("EFI")
        );
    }

    #[test]
    fn reads_ntfsresize() {
        let said = "Space in use       : 12 MB (0.5%)\nYou might resize at 11264000 bytes or 12 MB (freeing 2136 MB).\n";
        assert_eq!(parse_min(said), Some(11_264_000));
        assert_eq!(parse_min("ERROR: Volume is scheduled for check."), None);
        assert!(why_not("Run chkdsk /f and please try again").contains("check its disk"));
    }
}
