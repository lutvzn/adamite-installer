//! Finding and restoring firmware boot entries whose loaders are still on an EFI partition.

use crate::{disk::Disk, install::command};
use std::{
    fs,
    path::Path,
    process::{Command, Stdio},
};

const EFIVARS: &str = "/sys/firmware/efi/efivars";
const EFI_UNAVAILABLE: &str = "UEFI boot entries can't be written from this session. \
    Restart the installer in UEFI mode with firmware variables available.";

/// BIOS installs don't create a firmware entry. In UEFI mode check the runtime services without
/// writing a probe variable or changing the boot order.
pub(crate) fn check_install() -> Result<(), String> {
    if Path::new("/sys/firmware/efi/fw_platform_size").is_file() {
        check_access()?;
    }
    Ok(())
}

pub(crate) fn check_access() -> Result<(), String> {
    let mounts = fs::read_to_string("/proc/self/mountinfo").map_err(|e| e.to_string())?;
    if !writable_efivars(&mounts) || command("efibootmgr", &[], None).is_err() {
        return Err(EFI_UNAVAILABLE.into());
    }
    Ok(())
}

fn writable_efivars(mounts: &str) -> bool {
    let rw = |options: &str| options.split(',').any(|option| option == "rw");
    mounts
        .lines()
        .filter_map(|line| {
            let (mount, filesystem) = line.split_once(" - ")?;
            let mut mount = mount.split_whitespace().skip(4);
            if mount.next()? != EFIVARS {
                return None;
            }
            let access = mount.next()?;
            let mut filesystem = filesystem.split_whitespace();
            let kind = filesystem.next()?;
            let options = filesystem.nth(1)?;
            Some(kind == "efivarfs" && rw(access) && rw(options))
        })
        .next_back()
        .unwrap_or(false)
}

struct Known {
    label: &'static str,
    loader: &'static str,
    path: &'static [&'static str],
}

/// The loaders Adamite knows how to put back. The firmware label and path are a fixed pair.
const KNOWN: &[Known] = &[
    // Adamite uses Fedora's loader path and firmware label too.
    Known {
        label: "Fedora",
        loader: r"\EFI\fedora\shimx64.efi",
        path: &["EFI", "fedora", "shimx64.efi"],
    },
    Known {
        label: "Windows Boot Manager",
        loader: r"\EFI\Microsoft\Boot\bootmgfw.efi",
        path: &["EFI", "Microsoft", "Boot", "bootmgfw.efi"],
    },
    Known {
        label: "ubuntu",
        loader: r"\EFI\ubuntu\shimx64.efi",
        path: &["EFI", "ubuntu", "shimx64.efi"],
    },
];

/// A known loader on the EFI partition with no matching entry in the firmware.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub label: String,
    loader: &'static str,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct BootTarget {
    partition: u32,
    part_uuid: String,
    loader: String,
}

/// The known entries that are on this EFI partition and missing from the firmware. `mount` is a
/// read-only mounted FAT EFI partition.
pub fn missing(disk: &Disk, number: u32, mount: &Path) -> Result<(String, Vec<Entry>), String> {
    ensure_esp(disk, number)?;
    let uuid = partition_uuid(disk, number)?;
    let firmware = firmware_targets()?;
    let entries = plan(mount, number, &uuid, &firmware)?;
    Ok((uuid, entries))
}

/// Creates one missing entry with efibootmgr. It never deletes or changes another entry.
pub fn restore(disk: &Disk, number: u32, entry: &Entry) -> Result<(), String> {
    let args = restore_args(disk, number, entry)?;
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    command("efibootmgr", &args, None)
}

fn ensure_esp(disk: &Disk, number: u32) -> Result<(), String> {
    let part = disk
        .parts
        .iter()
        .find(|p| p.number == number)
        .ok_or_else(|| format!("Partition {number} isn't on this disk."))?;
    if part.kind != "EFI System" || part.fstype != "vfat" {
        return Err(format!("Partition {number} isn't an EFI system partition."));
    }
    Ok(())
}

pub(crate) fn partition_uuid(disk: &Disk, number: u32) -> Result<String, String> {
    let part = disk.partition(number);
    let output = Command::new("blkid")
        .args(["-c", "/dev/null", "-s", "PARTUUID", "-o", "value", &part])
        .env("LC_ALL", "C.UTF-8")
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("blkid: {e}"))?;
    if !output.status.success() {
        let said = String::from_utf8_lossy(&output.stderr);
        let said = said.trim();
        return Err(if said.is_empty() {
            format!("{part}: no partition UUID")
        } else {
            format!("{part}: {said}")
        });
    }
    let said = std::str::from_utf8(&output.stdout)
        .map_err(|_| format!("{part}: blkid output isn't text"))?;
    canonical_uuid(said.trim()).map_err(|_| format!("{part}: malformed PARTUUID"))
}

fn firmware_targets() -> Result<Vec<BootTarget>, String> {
    let output = Command::new("efibootmgr")
        .arg("-v")
        .env("LC_ALL", "C.UTF-8")
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("efibootmgr: {e}"))?;
    if !output.status.success() {
        let said = String::from_utf8_lossy(&output.stderr);
        let said = said.trim();
        return Err(if said.is_empty() {
            format!("efibootmgr -v failed ({})", output.status)
        } else {
            format!("efibootmgr -v failed: {said}")
        });
    }
    let text = std::str::from_utf8(&output.stdout)
        .map_err(|_| "efibootmgr -v: output isn't text".to_owned())?;
    parse_efibootmgr(text)
}

/// Parses `efibootmgr -v`. Only entries with a GPT hard-disk node and a file loader can match.
fn parse_efibootmgr(text: &str) -> Result<Vec<BootTarget>, String> {
    let mut targets = Vec::new();
    let mut nonempty = false;
    for (index, raw) in text.lines().enumerate() {
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        if line.is_empty()
            || (line.starts_with(' ')
                && matches!(line.split_whitespace().next(), Some("dp:" | "data:")))
        {
            continue;
        }
        nonempty = true;
        let bad = |what: &str| format!("efibootmgr -v line {}: {what}", index + 1);
        if is_header(line) {
            continue;
        }
        let bytes = line.as_bytes();
        if bytes.len() < 10 || &bytes[..4] != b"Boot" {
            return Err(bad("unexpected line"));
        }
        if !bytes[4..8].iter().all(u8::is_ascii_hexdigit) {
            return Err(bad("bad boot number"));
        }
        if !matches!(bytes[8], b'*' | b' ') || bytes[9] != b' ' {
            return Err(bad("bad boot entry status"));
        }
        let rest = &line[10..];
        let (label, path) = rest
            .split_once('\t')
            .ok_or_else(|| bad("missing device path"))?;
        if label.is_empty() || label.chars().any(char::is_control) {
            return Err(bad("bad label"));
        }
        if path.is_empty() {
            return Err(bad("empty device path"));
        }
        if let Some(hd) = path
            .strip_prefix("HD(")
            .or_else(|| path.split_once("/HD(").map(|(_, hd)| hd))
        {
            if let Some(target) = parse_hd(hd, &bad)? {
                targets.push(target);
            }
        } else if !valid_device_path(path) {
            return Err(bad("bad device path"));
        }
    }
    if !nonempty {
        return Err("efibootmgr -v: empty output".into());
    }
    Ok(targets)
}

fn is_header(line: &str) -> bool {
    ["BootCurrent:", "BootNext:", "BootOrder:", "Timeout:"]
        .iter()
        .any(|prefix| line.starts_with(prefix))
}

fn valid_device_path(path: &str) -> bool {
    path.as_bytes().first().is_some_and(u8::is_ascii_uppercase)
        && path.contains('(')
        && path.contains(')')
}

fn parse_hd(rest: &str, bad: &impl Fn(&str) -> String) -> Result<Option<BootTarget>, String> {
    let close = rest.find(')').ok_or_else(|| bad("unterminated HD node"))?;
    let inside = &rest[..close];
    let after = &rest[close + 1..];
    let fields: Vec<&str> = inside.split(',').collect();
    if fields.len() != 5 {
        return Err(bad("bad HD node"));
    }
    let partition: u32 = parse_decimal(fields[0]).ok_or_else(|| bad("bad partition number"))?;
    if partition == 0 {
        return Err(bad("bad partition number"));
    }
    match fields[1] {
        "GPT" => {}
        "MBR" => return Ok(None),
        _ => return Err(bad("bad HD partition type")),
    }
    let part_uuid = canonical_uuid(fields[2]).map_err(|_| bad("bad GPT partition UUID"))?;
    parse_hex(fields[3]).ok_or_else(|| bad("bad HD start"))?;
    parse_hex(fields[4]).ok_or_else(|| bad("bad HD size"))?;
    let loader = if let Some(file) = after.strip_prefix("/File(") {
        file.split_once(')')
            .map(|(loader, _)| loader)
            .ok_or_else(|| bad("unterminated File node"))?
    } else if let Some(loader) = after
        .strip_prefix('/')
        .filter(|path| path.starts_with('\\'))
    {
        // Older efibootmgr renders the File node as the path alone.
        loader
    } else {
        return Ok(None);
    };
    validate_loader_path(loader).map_err(|_| bad("bad loader path"))?;
    Ok(Some(BootTarget {
        partition,
        part_uuid,
        loader: loader.to_owned(),
    }))
}

fn parse_decimal(text: &str) -> Option<u32> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

fn parse_hex(text: &str) -> Option<u64> {
    let digits = text
        .strip_prefix("0x")
        .or_else(|| text.strip_prefix("0X"))?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u64::from_str_radix(digits, 16).ok()
}

fn canonical_uuid(text: &str) -> Result<String, String> {
    let bytes = text.as_bytes();
    if bytes.len() != 36 {
        return Err("not a UUID".into());
    }
    for (index, byte) in bytes.iter().enumerate() {
        let hyphen = matches!(index, 8 | 13 | 18 | 23);
        if hyphen != (*byte == b'-') || (!hyphen && !byte.is_ascii_hexdigit()) {
            return Err("not a UUID".into());
        }
    }
    Ok(text.to_ascii_lowercase())
}

fn validate_loader_path(path: &str) -> Result<(), ()> {
    let rest = path.strip_prefix('\\').ok_or(())?;
    if rest.is_empty() || path.ends_with('\\') {
        return Err(());
    }
    if path.chars().any(|c| c.is_control() || c == '/') {
        return Err(());
    }
    for part in rest.split('\\') {
        if part.is_empty() || part == "." || part == ".." {
            return Err(());
        }
    }
    Ok(())
}

fn plan(
    mount: &Path,
    number: u32,
    part_uuid: &str,
    firmware: &[BootTarget],
) -> Result<Vec<Entry>, String> {
    let part_uuid = canonical_uuid(part_uuid)?;
    let mut missing = Vec::new();
    for known in KNOWN {
        if !is_real_file(mount, known.path)? {
            continue;
        }
        let present = firmware.iter().any(|target| {
            target.partition == number
                && target.part_uuid == part_uuid
                && target.loader.eq_ignore_ascii_case(known.loader)
        });
        if !present {
            missing.push(Entry {
                label: known.label.to_owned(),
                loader: known.loader,
            });
        }
    }
    Ok(missing)
}

/// Whether the path beneath `mount` is a regular file with no symlink in any component.
fn is_real_file(mount: &Path, parts: &[&str]) -> Result<bool, String> {
    let mut path = mount.to_path_buf();
    for (index, part) in parts.iter().enumerate() {
        path.push(part);
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(format!("{}: {e}", path.display())),
        };
        let kind = metadata.file_type();
        if kind.is_symlink() {
            return Ok(false);
        }
        if index + 1 == parts.len() {
            return Ok(kind.is_file());
        }
        if !kind.is_dir() {
            return Ok(false);
        }
    }
    Ok(false)
}

fn restore_args(disk: &Disk, number: u32, entry: &Entry) -> Result<Vec<String>, String> {
    ensure_esp(disk, number)?;
    let known = KNOWN
        .iter()
        .find(|known| known.loader == entry.loader)
        .ok_or_else(|| "Unknown boot loader.".to_owned())?;
    if entry.label != known.label {
        return Err("Boot entry label doesn't match its loader.".into());
    }
    let part = number.to_string();
    Ok(vec![
        "--quiet".into(),
        "--create".into(),
        "--disk".into(),
        disk.path(),
        "--part".into(),
        part,
        "--label".into(),
        known.label.into(),
        "--loader".into(),
        known.loader.into(),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::disk::{Kind, Part};
    use std::{
        collections::HashSet,
        os::unix::fs::symlink,
        path::PathBuf,
        sync::atomic::{AtomicUsize, Ordering},
    };

    #[test]
    fn checks_both_mount_and_filesystem_access() {
        let entry = |mount, superblock| {
            format!("22 21 0:14 / {EFIVARS} {mount} shared:1 - efivarfs efivarfs {superblock}\n")
        };
        let rw = entry("rw,nosuid,nodev", "rw");
        assert!(writable_efivars(&rw));
        assert!(!writable_efivars(""));
        assert!(!writable_efivars(&entry("ro", "rw")));
        assert!(!writable_efivars(&entry("rw", "ro")));
        assert!(!writable_efivars(&rw.replace("efivarfs", "tmpfs")));
        assert!(!writable_efivars(&(rw + &entry("ro", "rw"))));
    }

    const UUID: &str = "01234567-89ab-cdef-0123-456789abcdef";
    const OTHER: &str = "fedcba98-7654-3210-fedc-ba9876543210";

    fn scratch(name: &str) -> PathBuf {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let serial = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "adamite-firmware-{name}-{}-{serial}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn disk(number: u32) -> Disk {
        Disk {
            seq: 7,
            size: 100_000_000_000,
            model: String::new(),
            serial: String::new(),
            kind: Kind::Internal,
            partitions: 1,
            windows: false,
            parts: vec![Part {
                number,
                start: 1 << 20,
                size: 512 << 20,
                fstype: "vfat".into(),
                kind: "EFI System".into(),
                label: "EFI".into(),
            }],
        }
    }

    fn target(partition: u32, part_uuid: &str, loader: &str) -> BootTarget {
        BootTarget {
            partition,
            part_uuid: part_uuid.into(),
            loader: loader.into(),
        }
    }

    fn install_known_loaders(mount: &Path) {
        for known in KNOWN {
            let path = mount.join(
                known
                    .path
                    .iter()
                    .fold(PathBuf::new(), |p, part| p.join(part)),
            );
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, b"loader").unwrap();
        }
    }

    #[test]
    fn known_pairs_are_fixed_and_consistent() {
        let mut labels = HashSet::new();
        let mut loaders = HashSet::new();
        for known in KNOWN {
            assert!(labels.insert(known.label));
            assert!(loaders.insert(known.loader.to_ascii_lowercase()));
            let path = format!("\\{}", known.path.join("\\"));
            assert_eq!(path, known.loader);
            assert!(validate_loader_path(known.loader).is_ok());
        }
        assert_eq!(
            KNOWN.iter().map(|k| k.label).collect::<Vec<_>>(),
            ["Fedora", "Windows Boot Manager", "ubuntu"]
        );
    }

    #[test]
    fn parses_firmware_entries() {
        let upper = UUID.to_ascii_uppercase();
        let text = format!(
            "BootCurrent: 0002\n\
             Timeout: 1 seconds\n\
             BootOrder: 0002,0000,0001\n\
             Boot0000* Windows Boot Manager\tHD(1,GPT,{upper},0x800,0x32000)/File(\\EFI\\Microsoft\\Boot\\bootmgfw.efi)WINDOWS.........x...B...\n\
             Boot0001  ubuntu\tHD(1,GPT,{UUID},0x800,0x100000)/File(\\EFI\\ubuntu\\shimx64.efi)\n\
             Boot0002* Fedora\tHD(1,GPT,{UUID},0x800,0x32000)/File(\\EFI\\fedora\\shimx64.efi)\n\
             Boot0003* UEFI: PXE\tPciRoot(0x0)/Pci(0x1,0x0)/Pci(0x0,0x0)\n\
             Boot0004* Old\tHD(2,MBR,0x1234,0x800,0x32000)/File(\\EFI\\old\\loader.efi)\n\
             Boot0005* disk\tHD(1,GPT,{UUID},0x800,0x32000)\n\
             \x20     dp: 01 02 03\n\
             \x20   data: 12 34\n\
             Boot0006* Full\tPciRoot(0x0)/Pci(0x2,0x0)/HD(1,GPT,{UUID},0x800,0x32000)/File(\\EFI\\fedora\\shimx64.efi)\n\
             Boot0007* Fedora\tHD(1,GPT,{UUID},0x800,0x32000)/\\EFI\\fedora\\shimx64.efi\n"
        );
        let parsed = parse_efibootmgr(&text).unwrap();
        assert_eq!(
            parsed,
            [
                target(1, UUID, r"\EFI\Microsoft\Boot\bootmgfw.efi"),
                target(1, UUID, r"\EFI\ubuntu\shimx64.efi"),
                target(1, UUID, r"\EFI\fedora\shimx64.efi"),
                target(1, UUID, r"\EFI\fedora\shimx64.efi"),
                target(1, UUID, r"\EFI\fedora\shimx64.efi"),
            ]
        );
        assert_eq!(parse_efibootmgr("BootOrder: 0000\n").unwrap(), []);
    }

    #[test]
    fn rejects_malformed_firmware_data() {
        let malformed = [
            "".to_owned(),
            "\n".to_owned(),
            "garbage\n".to_owned(),
            "Boot0000* no path\n".to_owned(),
            "Boot00* Fedora\tHD(1,GPT,01234567-89ab-cdef-0123-456789abcdef,0x800,0x32000)/File(\\EFI\\x.efi)\n".to_owned(),
            "Boot0000! Fedora\tHD(1,GPT,01234567-89ab-cdef-0123-456789abcdef,0x800,0x32000)/File(\\EFI\\x.efi)\n".to_owned(),
            "Boot0000* \tHD(1,GPT,01234567-89ab-cdef-0123-456789abcdef,0x800,0x32000)/File(\\EFI\\x.efi)\n".to_owned(),
            "Boot0000* Fedora\tnot a path\n".to_owned(),
            "Boot0000* Fedora\tHD(1,GPT,01234567-89ab-cdef-0123-456789abcdef,0x800)/File(\\EFI\\x.efi)\n".to_owned(),
            "Boot0000* Fedora\tHD(1,GPT,not-a-uuid,0x800,0x32000)/File(\\EFI\\x.efi)\n".to_owned(),
            "Boot0000* Fedora\tHD(1,GPT,01234567-89ab-cdef-0123-456789abcdef,0xZZ,0x32000)/File(\\EFI\\x.efi)\n".to_owned(),
            "Boot0000* Fedora\tHD(1,GPT,01234567-89ab-cdef-0123-456789abcdef,0x800,0x32000)/File(\\EFI\\x.efi\n".to_owned(),
            "Boot0000* Fedora\tHD(1,GPT,01234567-89ab-cdef-0123-456789abcdef,0x800,0x32000)/File(EFI\\x.efi)\n".to_owned(),
            "Boot0000* Fedora\tHD(1,GPT,01234567-89ab-cdef-0123-456789abcdef,0x800,0x32000)/File(\\EFI\\..\\x.efi)\n".to_owned(),
            "Boot0000* Fedora\tHD(0,GPT,01234567-89ab-cdef-0123-456789abcdef,0x800,0x32000)/File(\\EFI\\x.efi)\n".to_owned(),
        ];
        for bad in malformed {
            assert!(parse_efibootmgr(&bad).is_err(), "accepted {bad:?}");
        }
    }

    #[test]
    fn plans_missing_entries_by_partition_uuid_and_loader() {
        let root = scratch("plan");
        let mount = root.join("esp");
        fs::create_dir_all(&mount).unwrap();
        install_known_loaders(&mount);

        let found = plan(&mount, 2, &UUID.to_ascii_uppercase(), &[]).unwrap();
        assert_eq!(
            found.iter().map(|e| e.label.as_str()).collect::<Vec<_>>(),
            ["Fedora", "Windows Boot Manager", "ubuntu"]
        );

        // Fedora is present, duplicated, and the other entries are for the wrong partition, UUID,
        // or loader.
        let firmware = vec![
            target(2, UUID, r"\EFI\fedora\shimx64.efi"),
            target(2, UUID, r"\EFI\Fedora\SHIMX64.EFI"),
            target(1, UUID, r"\EFI\Microsoft\Boot\bootmgfw.efi"),
            target(2, OTHER, r"\EFI\Microsoft\Boot\bootmgfw.efi"),
            target(2, UUID, r"\EFI\Microsoft\Boot\bootmgfw.old"),
        ];
        let found = plan(&mount, 2, UUID, &firmware).unwrap();
        assert_eq!(
            found,
            [
                Entry {
                    label: "Windows Boot Manager".into(),
                    loader: r"\EFI\Microsoft\Boot\bootmgfw.efi",
                },
                Entry {
                    label: "ubuntu".into(),
                    loader: r"\EFI\ubuntu\shimx64.efi",
                },
            ]
        );

        let none = plan(&root.join("missing"), 2, UUID, &[]).unwrap();
        assert!(none.is_empty());
        assert!(plan(&mount, 2, "not-a-uuid", &[]).is_err());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn only_real_regular_files_count() {
        let root = scratch("links");
        let mount = root.join("esp");
        let outside = root.join("outside");
        fs::create_dir_all(outside.join("EFI/fedora")).unwrap();
        fs::write(outside.join("EFI/fedora/shimx64.efi"), b"loader").unwrap();
        fs::create_dir_all(mount.join("EFI/ubuntu")).unwrap();
        fs::write(mount.join("EFI/ubuntu/shimx64.efi"), b"loader").unwrap();
        fs::create_dir_all(mount.join("EFI/Microsoft/Boot")).unwrap();
        symlink(outside.join("EFI/fedora"), mount.join("EFI/fedora")).unwrap();
        symlink(
            outside.join("EFI/fedora/shimx64.efi"),
            mount.join("EFI/Microsoft/Boot/bootmgfw.efi"),
        )
        .unwrap();

        let found = plan(&mount, 1, UUID, &[]).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].label, "ubuntu");
        fs::remove_dir_all(root).unwrap();

        let root = scratch("shape");
        let mount = root.join("esp");
        fs::create_dir_all(mount.join("EFI")).unwrap();
        fs::write(mount.join("EFI/fedora"), b"not a directory").unwrap();
        fs::create_dir_all(mount.join("EFI/ubuntu/shimx64.efi")).unwrap();
        fs::create_dir_all(mount.join("EFI/Microsoft/Boot/bootmgfw.efi")).unwrap();
        assert!(plan(&mount, 1, UUID, &[]).unwrap().is_empty());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn builds_safe_restore_arguments() {
        let disk = disk(2);
        let entry = Entry {
            label: "Fedora".into(),
            loader: r"\EFI\fedora\shimx64.efi",
        };
        let args = restore_args(&disk, 2, &entry).unwrap();
        assert_eq!(
            args,
            [
                "--quiet",
                "--create",
                "--disk",
                "/dev/disk/by-diskseq/7",
                "--part",
                "2",
                "--label",
                "Fedora",
                "--loader",
                r"\EFI\fedora\shimx64.efi",
            ]
        );
        assert!(
            !args
                .iter()
                .any(|a| a.contains("delete") || a.contains("remove") || a == "--bootnum")
        );

        // A label changed by the caller isn't a known pair.
        let changed = Entry {
            label: "Fedora\n--delete".into(),
            loader: entry.loader,
        };
        assert!(restore_args(&disk, 2, &changed).is_err());
        let unknown = Entry {
            label: "Other".into(),
            loader: r"\EFI\other\loader.efi",
        };
        assert!(restore_args(&disk, 2, &unknown).is_err());
        assert!(restore_args(&disk, 1, &entry).is_err());

        let mut not_esp = disk.clone();
        not_esp.parts[0].kind = "Linux filesystem".into();
        assert!(restore_args(&not_esp, 2, &entry).is_err());
        let mut not_fat = disk.clone();
        not_fat.parts[0].fstype = "ext4".into();
        assert!(restore_args(&not_fat, 2, &entry).is_err());

        for (label, loader) in [
            ("Windows Boot Manager", r"\EFI\Microsoft\Boot\bootmgfw.efi"),
            ("ubuntu", r"\EFI\ubuntu\shimx64.efi"),
        ] {
            let entry = Entry {
                label: label.into(),
                loader,
            };
            let args = restore_args(&disk, 2, &entry).unwrap();
            assert!(args.windows(2).any(|pair| pair == ["--label", label]));
            assert!(args.windows(2).any(|pair| pair == ["--loader", loader]));
            assert!(!args.iter().any(|a| a.contains("delete")));
        }
    }
}
