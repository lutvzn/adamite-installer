//! A durable marker for the EFI partition-type switch next to another Fedora.
//!
//! Adamite's new EFI partition is FAT, so the marker stays across reboots and power loss. It records
//! only the partition numbers and PARTUUIDs: no device paths, and nothing secret.

use crate::disk::Disk;
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    process::Command,
};

const MARKER: &str = ".adamite-efi-switch";
const MAGIC: &str = "adamite-efi-switch";
const VERSION: &str = "1";
const MAX_MARKER: usize = 256;
// Linux's O_NOFOLLOW. It is the same on every Linux architecture, and std doesn't expose it.
const O_NOFOLLOW: i32 = 0o400000;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Marker {
    original: u32,
    original_partuuid: String,
    esp_partuuid: String,
}

/// Writes the marker on Adamite's new EFI partition, synced before the original EFI partition's type
/// is changed. `new_esp` must be the full by-diskseq partition path on `disk`.
pub fn record(disk: &Disk, original: u32, new_esp: &str, mount: &Path) -> Result<(), String> {
    record_with(disk, original, new_esp, mount, live_partuuid)
}

fn record_with(
    disk: &Disk,
    original: u32,
    new_esp: &str,
    mount: &Path,
    partuuid: impl Fn(&str) -> Option<String>,
) -> Result<(), String> {
    let new = partition_number(disk, new_esp)?;
    if original == 0 {
        return Err("The original EFI partition number is zero.".into());
    }
    if original == new {
        return Err("Adamite's EFI partition can't be the original EFI partition.".into());
    }
    // The new partition may be newer than a snapshot of the disk, so only check the original here.
    if !disk.parts.iter().any(|part| part.number == original) {
        return Err(format!("Partition {original} isn't on this disk."));
    }
    let original_partuuid = partuuid(&disk.partition(original))
        .filter(|id| valid_identifier(id))
        .ok_or("The original EFI partition has no PARTUUID.")?;
    let esp_partuuid = partuuid(&disk.partition(new))
        .filter(|id| valid_identifier(id))
        .ok_or("Adamite's EFI partition has no PARTUUID.")?;
    if original_partuuid == esp_partuuid {
        return Err("The two EFI partitions have the same PARTUUID.".into());
    }
    write_marker(
        mount,
        &Marker {
            original,
            original_partuuid,
            esp_partuuid,
        },
    )
}

/// Removes the marker and syncs the directory, after the original EFI partition has its type back.
pub fn clear(mount: &Path) -> Result<(), String> {
    let path = marker_path(mount);
    match fs::remove_file(&path) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(format!("{}: {error}", path.display())),
    }
    sync_dir(mount)
}

/// The original EFI partition number, if an interrupted switch left a valid marker on the new EFI
/// partition mounted at `mount`. It only reads identifiers and checks the current disk state.
pub fn pending(disk: &Disk, esp: u32, mount: &Path) -> Option<u32> {
    pending_with(disk, esp, mount, live_partuuid)
}

fn pending_with(
    disk: &Disk,
    esp: u32,
    mount: &Path,
    partuuid: impl Fn(&str) -> Option<String>,
) -> Option<u32> {
    let marker = read_marker(mount)?;
    let original = marker.original;
    if original == 0 || esp == 0 || original == esp {
        return None;
    }
    let original_part = disk.parts.iter().find(|part| part.number == original)?;
    let esp_part = disk.parts.iter().find(|part| part.number == esp)?;
    if original_part.number == esp_part.number {
        return None;
    }
    // Also accept a switch that stopped after restoring the type but before clearing the marker.
    if !matches!(
        original_part.kind.as_str(),
        "Linux filesystem" | "EFI System"
    ) || original_part.fstype != "vfat"
    {
        return None;
    }
    if esp_part.kind != "EFI System" || esp_part.fstype != "vfat" {
        return None;
    }
    let live_original = partuuid(&disk.partition(original))?;
    let live_esp = partuuid(&disk.partition(esp))?;
    if live_original != marker.original_partuuid || live_esp != marker.esp_partuuid {
        return None;
    }
    Some(original)
}

fn marker_path(mount: &Path) -> PathBuf {
    mount.join(MARKER)
}

fn partition_number(disk: &Disk, path: &str) -> Result<u32, String> {
    let prefix = format!("{}-part", disk.path());
    let number = path
        .strip_prefix(&prefix)
        .filter(|number| {
            !number.is_empty()
                && !number.starts_with('0')
                && number.bytes().all(|byte| byte.is_ascii_digit())
        })
        .and_then(|number| number.parse::<u32>().ok())
        .filter(|number| *number != 0)
        .ok_or("Adamite's EFI partition isn't a partition of this disk.")?;
    Ok(number)
}

fn live_partuuid(partition: &str) -> Option<String> {
    let output = Command::new("blkid")
        .args(["-c", "/dev/null", "-s", "PARTUUID", "-o", "value"])
        .arg(partition)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let id = std::str::from_utf8(&output.stdout).ok()?.trim();
    valid_identifier(id).then(|| id.to_owned())
}

fn valid_identifier(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

fn encode(marker: &Marker) -> String {
    format!(
        "{MAGIC} {VERSION} {} {} {}\n",
        marker.original, marker.original_partuuid, marker.esp_partuuid
    )
}

fn parse(bytes: &[u8]) -> Option<Marker> {
    if bytes.len() > MAX_MARKER {
        return None;
    }
    let text = std::str::from_utf8(bytes).ok()?;
    // The final newline is written last, so a truncated marker is never accepted.
    let line = text.strip_suffix('\n')?;
    if line.contains(['\n', '\r']) {
        return None;
    }
    let mut fields = line.split(' ');
    if fields.next()? != MAGIC || fields.next()? != VERSION {
        return None;
    }
    let original = fields.next()?;
    if original.is_empty()
        || original.starts_with('0')
        || !original.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    let original: u32 = original.parse().ok().filter(|number| *number != 0)?;
    let original_partuuid = fields.next()?;
    let esp_partuuid = fields.next()?;
    if fields.next().is_some()
        || !valid_identifier(original_partuuid)
        || !valid_identifier(esp_partuuid)
        || original_partuuid == esp_partuuid
    {
        return None;
    }
    Some(Marker {
        original,
        original_partuuid: original_partuuid.to_owned(),
        esp_partuuid: esp_partuuid.to_owned(),
    })
}

fn write_marker(mount: &Path, marker: &Marker) -> Result<(), String> {
    let path = marker_path(mount);
    let data = encode(marker);
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o644)
        .custom_flags(O_NOFOLLOW)
        .open(&path)
        .map_err(|error| format!("{}: {error}", path.display()))?;
    let written = (|| -> io::Result<()> {
        file.write_all(data.as_bytes())?;
        file.sync_all()?;
        sync_dir_io(mount)
    })();
    drop(file);
    if let Err(error) = written {
        // Don't leave a partial marker behind if writing or syncing it failed.
        let _ = fs::remove_file(&path);
        let _ = sync_dir_io(mount);
        return Err(format!("{}: {error}", path.display()));
    }
    Ok(())
}

fn read_marker(mount: &Path) -> Option<Marker> {
    let path = marker_path(mount);
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(O_NOFOLLOW)
        .open(&path)
        .ok()?;
    let metadata = file.metadata().ok()?;
    if !metadata.is_file() || metadata.len() > MAX_MARKER as u64 {
        return None;
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    file.take(MAX_MARKER as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() > MAX_MARKER {
        return None;
    }
    parse(&bytes)
}

fn sync_dir(mount: &Path) -> Result<(), String> {
    sync_dir_io(mount).map_err(|error| format!("{}: {error}", mount.display()))
}

fn sync_dir_io(mount: &Path) -> io::Result<()> {
    File::open(mount)?.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::disk::{Kind, Part};
    use std::sync::atomic::{AtomicUsize, Ordering};

    const ORIGINAL_UUID: &str = "11111111-1111-1111-1111-111111111111";
    const ESP_UUID: &str = "22222222-2222-2222-2222-222222222222";

    struct TempMount(PathBuf);

    impl TempMount {
        fn new() -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let path = std::env::temp_dir().join(format!(
                "adamite-interrupted-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }

        fn marker(&self) -> PathBuf {
            marker_path(&self.0)
        }
    }

    impl Drop for TempMount {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn disk(original_kind: &str, original_fs: &str, esp_kind: &str, esp_fs: &str) -> Disk {
        Disk {
            seq: 7,
            size: 100_000_000_000,
            model: "test".into(),
            serial: "test".into(),
            kind: Kind::Internal,
            partitions: 2,
            windows: false,
            parts: vec![
                Part {
                    number: 3,
                    start: 0,
                    size: 512,
                    fstype: original_fs.into(),
                    kind: original_kind.into(),
                    label: String::new(),
                },
                Part {
                    number: 5,
                    start: 512,
                    size: 512,
                    fstype: esp_fs.into(),
                    kind: esp_kind.into(),
                    label: String::new(),
                },
            ],
        }
    }

    fn good_disk() -> Disk {
        disk("Linux filesystem", "vfat", "EFI System", "vfat")
    }

    fn live(partition: &str) -> Option<String> {
        match partition {
            "/dev/disk/by-diskseq/7-part3" => Some(ORIGINAL_UUID.into()),
            "/dev/disk/by-diskseq/7-part5" => Some(ESP_UUID.into()),
            _ => None,
        }
    }

    fn write_good(mount: &TempMount) {
        write_marker(
            mount.path(),
            &Marker {
                original: 3,
                original_partuuid: ORIGINAL_UUID.into(),
                esp_partuuid: ESP_UUID.into(),
            },
        )
        .unwrap();
    }

    #[test]
    fn records_small_versioned_identifiers_only() {
        let mount = TempMount::new();
        record_with(
            &good_disk(),
            3,
            "/dev/disk/by-diskseq/7-part5",
            mount.path(),
            live,
        )
        .unwrap();
        let data = fs::read_to_string(mount.marker()).unwrap();
        assert_eq!(
            data,
            format!("adamite-efi-switch 1 3 {ORIGINAL_UUID} {ESP_UUID}\n")
        );
        assert!(!data.contains("/dev"));
        assert!(data.len() <= MAX_MARKER);
        assert_eq!(pending_with(&good_disk(), 5, mount.path(), live), Some(3));
    }

    #[test]
    fn record_rejects_wrong_or_missing_partitions() {
        let mount = TempMount::new();
        let d = good_disk();
        for path in [
            "/dev/sda5",
            "/dev/disk/by-diskseq/8-part5",
            "/dev/disk/by-diskseq/7-part05",
            "/dev/disk/by-diskseq/7-part0",
            "/dev/disk/by-diskseq/7-part5000000000",
            "/dev/disk/by-diskseq/7-part5/extra",
        ] {
            assert!(
                record_with(&d, 3, path, mount.path(), live).is_err(),
                "{path}"
            );
        }
        assert!(record_with(&d, 3, "/dev/disk/by-diskseq/7-part3", mount.path(), live).is_err());
        assert!(record_with(&d, 4, "/dev/disk/by-diskseq/7-part5", mount.path(), live).is_err());
        assert!(record_with(&d, 0, "/dev/disk/by-diskseq/7-part5", mount.path(), live).is_err());
        assert!(!mount.marker().exists());
        assert!(
            record_with(&d, 3, "/dev/disk/by-diskseq/7-part5", mount.path(), |_| {
                None
            })
            .is_err()
        );
        assert!(!mount.marker().exists());
    }

    #[test]
    fn records_from_a_disk_snapshot_before_the_new_partition() {
        let mount = TempMount::new();
        let mut old = good_disk();
        old.parts.retain(|part| part.number == 3);
        record_with(&old, 3, "/dev/disk/by-diskseq/7-part5", mount.path(), live).unwrap();
        assert_eq!(pending_with(&good_disk(), 5, mount.path(), live), Some(3));
    }

    #[test]
    fn refuses_to_overwrite_a_marker() {
        let mount = TempMount::new();
        write_good(&mount);
        let before = fs::read(mount.marker()).unwrap();
        let result = record_with(
            &good_disk(),
            3,
            "/dev/disk/by-diskseq/7-part5",
            mount.path(),
            |_| Some("33333333-3333-3333-3333-333333333333".into()),
        );
        assert!(result.is_err());
        assert_eq!(fs::read(mount.marker()).unwrap(), before);
    }

    #[test]
    fn refuses_symlink_marker_for_write_and_read() {
        let mount = TempMount::new();
        let target = mount.path().join("target");
        fs::write(&target, b"keep me").unwrap();
        std::os::unix::fs::symlink(&target, mount.marker()).unwrap();
        assert!(
            record_with(
                &good_disk(),
                3,
                "/dev/disk/by-diskseq/7-part5",
                mount.path(),
                live
            )
            .is_err()
        );
        assert_eq!(fs::read(&target).unwrap(), b"keep me");
        assert_eq!(pending_with(&good_disk(), 5, mount.path(), live), None);
        assert_eq!(fs::read(&target).unwrap(), b"keep me");
    }

    #[test]
    fn clear_removes_marker_and_is_idempotent() {
        let mount = TempMount::new();
        clear(mount.path()).unwrap();
        write_good(&mount);
        assert!(mount.marker().exists());
        clear(mount.path()).unwrap();
        assert!(!mount.marker().exists());
        clear(mount.path()).unwrap();
    }

    #[test]
    fn rejects_stale_markers() {
        let mount = TempMount::new();
        write_good(&mount);

        // If the type was restored already, recovery still clears the marker.
        assert_eq!(
            pending_with(
                &disk("EFI System", "vfat", "EFI System", "vfat"),
                5,
                mount.path(),
                live
            ),
            Some(3)
        );
        // Either filesystem is no longer FAT.
        assert_eq!(
            pending_with(
                &disk("Linux filesystem", "ext4", "EFI System", "vfat"),
                5,
                mount.path(),
                live
            ),
            None
        );
        assert_eq!(
            pending_with(
                &disk("Linux filesystem", "vfat", "EFI System", "ext4"),
                5,
                mount.path(),
                live
            ),
            None
        );
        // The new ESP isn't an ESP any more.
        assert_eq!(
            pending_with(
                &disk("Linux filesystem", "vfat", "Linux filesystem", "vfat"),
                5,
                mount.path(),
                live
            ),
            None
        );
        // The PARTUUIDs don't match the live partitions any more.
        assert_eq!(
            pending_with(&good_disk(), 5, mount.path(), |partition| {
                if partition.ends_with("-part3") {
                    Some("aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa".into())
                } else {
                    Some(ESP_UUID.into())
                }
            }),
            None
        );
        assert_eq!(
            pending_with(&good_disk(), 5, mount.path(), |partition| {
                if partition.ends_with("-part5") {
                    Some("bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb".into())
                } else {
                    Some(ORIGINAL_UUID.into())
                }
            }),
            None
        );
        assert_eq!(pending_with(&good_disk(), 5, mount.path(), |_| None), None);
        // Same partition named as both old and new.
        assert_eq!(pending_with(&good_disk(), 3, mount.path(), live), None);
        // Partition missing from the disk.
        assert_eq!(pending_with(&good_disk(), 6, mount.path(), live), None);
    }

    #[test]
    fn rejects_forged_or_malformed_markers() {
        let mount = TempMount::new();
        let valid = format!("adamite-efi-switch 1 3 {ORIGINAL_UUID} {ESP_UUID}\n");
        let forged = [
            String::new(),
            format!("adamite-efi-switch 1 3 {ORIGINAL_UUID} {ESP_UUID}"),
            format!("adamite-efi-switch 2 3 {ORIGINAL_UUID} {ESP_UUID}\n"),
            format!("adamite-efi-switch 1 03 {ORIGINAL_UUID} {ESP_UUID}\n"),
            format!("adamite-efi-switch 1 0 {ORIGINAL_UUID} {ESP_UUID}\n"),
            format!("adamite-efi-switch 1 -3 {ORIGINAL_UUID} {ESP_UUID}\n"),
            format!("adamite-efi-switch 1 3 {ORIGINAL_UUID} {ORIGINAL_UUID}\n"),
            format!("adamite-efi-switch 1 3 {ORIGINAL_UUID} {ESP_UUID} extra\n"),
            format!("adamite-efi-switch 1 3 {ORIGINAL_UUID}  {ESP_UUID}\n"),
            format!("adamite-efi-switch 1 3 {ORIGINAL_UUID} {ESP_UUID}\n\n"),
            format!("adamite-efi-switch 1 3 {ORIGINAL_UUID} {ESP_UUID}\r\n"),
            format!("adamite-efi-switch 1 3 /dev/sda1 {ESP_UUID}\n"),
            format!("adamite-efi-switch 1 3 {ORIGINAL_UUID} {ESP_UUID}\n# extra\n"),
            format!("adamite-efi-switch 1 3 {} {ESP_UUID}\n", "a".repeat(65)),
            format!("x{}", valid),
        ];
        assert!(parse(valid.as_bytes()).is_some());
        for text in forged {
            fs::write(mount.marker(), &text).unwrap();
            assert_eq!(
                pending_with(&good_disk(), 5, mount.path(), live),
                None,
                "{text:?}"
            );
        }
        // Oversized marker.
        fs::write(mount.marker(), vec![b'a'; MAX_MARKER + 1]).unwrap();
        assert_eq!(pending_with(&good_disk(), 5, mount.path(), live), None);
        // Missing marker.
        clear(mount.path()).unwrap();
        assert_eq!(pending_with(&good_disk(), 5, mount.path(), live), None);
    }

    #[test]
    fn accepts_only_one_trailing_newline_and_no_controls() {
        let mount = TempMount::new();
        let valid = format!("adamite-efi-switch 1 3 {ORIGINAL_UUID} {ESP_UUID}\n");
        fs::write(mount.marker(), valid.as_bytes()).unwrap();
        assert_eq!(pending_with(&good_disk(), 5, mount.path(), live), Some(3));
        assert_eq!(
            parse(format!("adamite-efi-switch 1 3 {ORIGINAL_UUID} {ESP_UUID}").as_bytes()),
            None
        );
    }
}
