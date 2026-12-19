//! Save a recovery key or a summary of the installer log to a separate FAT stick.

use crate::{disk::Disk, install};
use serde_json::Value;
use std::{
    collections::VecDeque,
    ffi::{CStr, CString, OsStr, c_char, c_int, c_ulong},
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    os::{
        fd::AsRawFd,
        unix::{
            ffi::OsStrExt,
            fs::{FileTypeExt, MetadataExt, OpenOptionsExt},
        },
    },
    path::Path,
    process::Command,
    sync::Mutex,
};

static EXPORT: Mutex<()> = Mutex::new(());
const NO_STICK: &str = "Insert one separate, unmounted, writable USB drive formatted as FAT.";

/// The currently eligible drive and volume. Use its description in the confirmation dialog.
pub fn destination(target: &Disk) -> Result<Destination, String> {
    let output = Command::new("lsblk")
        .args([
            "--json",
            "--bytes",
            "--tree",
            "--output",
            "NAME,TYPE,TRAN,RO,DISK-SEQ,FSTYPE,PARTTYPE,MOUNTPOINTS,PARTN,MAJ:MIN,SIZE,MODEL,SERIAL,UUID,PARTUUID,START",
        ])
        .output()
        .map_err(|e| format!("Couldn't inspect the USB drives: {e}"))?;
    if !output.status.success() {
        return Err("Couldn't inspect the USB drives.".into());
    }
    select_destination(&output.stdout, target.seq)
}

/// Recheck the confirmed USB destination before writing the key or diagnostics.
pub fn save_to(target: &Disk, expected: &Destination, key: Option<&str>) -> Result<String, String> {
    let _guard = EXPORT
        .lock()
        .map_err(|_| "The USB export is unavailable.")?;
    let (name, contents);
    let summary;
    if let Some(key) = key {
        name = "adamite-recovery-key";
        contents = key.as_bytes();
    } else {
        name = "adamite-installer-diagnostics";
        let mut log = OpenOptions::new()
            .read(true)
            .custom_flags(O_NOFOLLOW | O_NONBLOCK)
            .open(install::LOG)
            .map_err(|e| format!("Couldn't open the installer log: {e}"))?;
        let read_error = |e| format!("Couldn't read the installer log: {e}");
        let metadata = log.metadata().map_err(read_error)?;
        if !metadata.is_file() {
            return Err("The installer log isn't a regular file.".into());
        }
        let start = metadata.len().saturating_sub(LOG_LIMIT);
        log.seek(SeekFrom::Start(start)).map_err(read_error)?;
        let mut bytes = Vec::new();
        log.take(LOG_LIMIT)
            .read_to_end(&mut bytes)
            .map_err(read_error)?;
        summary = sanitize(&bytes, start != 0);
        contents = summary.as_bytes();
    }

    let current = destination(target)?;
    if &current != expected {
        return Err("The USB drive changed. Check the destination and try again.".into());
    }
    let filename = save_on_volume(&current, name, contents)?;
    Ok(format!("Saved {filename}. You can remove the USB drive."))
}

#[derive(Clone, PartialEq, Eq)]
pub struct Destination {
    volume: Volume,
    disk_device: u64,
    size: u64,
    model: String,
    serial: String,
    // Include geometry and identifiers in the confirmation check, without exposing them.
    layout: Vec<Value>,
}

impl Destination {
    /// Plain text, including a session-specific disk number to distinguish identical sticks.
    pub fn description(&self) -> String {
        fn display(text: &str) -> String {
            text.chars()
                .filter(|c| {
                    !c.is_control()
                        && !matches!(
                            c,
                            '\u{061c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
                                | '\u{2060}'..='\u{206f}' | '\u{feff}'
                        )
                })
                .take(80)
                .collect::<String>()
                .trim()
                .to_owned()
        }
        let model = display(&self.model);
        let serial = display(&self.serial);
        let model = if model.is_empty() {
            "USB drive"
        } else {
            &model
        };
        let mut description = format!(
            "{model}, {} (USB disk {}",
            crate::disk::size(self.size),
            self.volume.seq
        );
        if let Some(n) = self.volume.part {
            description.push_str(&format!(", partition {n}"));
        }
        description.push(')');
        if !serial.is_empty() {
            description.push_str(&format!("\nSerial: {serial}"));
        }
        description
    }
}

#[derive(Clone, PartialEq, Eq)]
struct Volume {
    seq: u64,
    part: Option<u32>,
    device: u64,
}

impl Volume {
    fn path(&self) -> String {
        let base = format!("/dev/disk/by-diskseq/{}", self.seq);
        match self.part {
            Some(n) => format!("{base}-part{n}"),
            None => base,
        }
    }

    fn open(&self, flags: c_int) -> io::Result<File> {
        // The system-managed by-diskseq link is intentional. Verify the opened block node rather
        // than trusting a symlink lookup if the stick was unplugged and a device number reused.
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(O_NONBLOCK | flags)
            .open(self.path())?;
        let metadata = file.metadata()?;
        if !metadata.file_type().is_block_device() || metadata.rdev() != self.device {
            return Err(io::Error::other("the USB device changed"));
        }
        self.check_sequence(&file)?;
        Ok(file)
    }

    fn check_sequence(&self, file: &File) -> io::Result<()> {
        let mut seq = 0u64;
        // BLKGETDISKSEQ returns the whole disk's sequence number even for a partition.
        cvt(unsafe { ioctl(file.as_raw_fd(), BLKGETDISKSEQ, &raw mut seq) })?;
        if seq != self.seq {
            return Err(io::Error::other("the USB device changed"));
        }
        Ok(())
    }
}

fn select_destination(json: &[u8], target: u64) -> Result<Destination, String> {
    let error = "Couldn't verify which USB drive is safe to use.";
    let json: Value = serde_json::from_slice(json).map_err(|_| error)?;
    let disks = json["blockdevices"].as_array().ok_or(error)?;
    let mut selected = None;
    for disk in disks {
        if let Some(candidate) = fat_destination(disk, target)? {
            if selected.is_some() {
                return Err(
                    "More than one USB drive qualifies. Leave only the export drive plugged in."
                        .into(),
                );
            }
            selected = Some(candidate);
        }
    }
    selected.ok_or_else(|| NO_STICK.into())
}

fn fat_destination(disk: &Value, target: u64) -> Result<Option<Destination>, String> {
    if disk["type"] != "disk" || disk["tran"] != "usb" || !unused(disk) {
        return Ok(None);
    }
    let Some(parts) = children(disk) else {
        return Err("Couldn't verify the USB drive's partitions.".into());
    };
    if disk["disk-seq"].as_u64() == Some(target)
        || parts.iter().any(|part| {
            part["type"] != "part"
                || !unused(part)
                || !children(part).is_some_and(<[Value]>::is_empty)
                || part["parttype"].as_str().is_none_or(is_efi)
        })
    {
        return Ok(None);
    }
    if parts.iter().filter(|part| part["fstype"] == "vfat").count() > 1 {
        return Err(
            "A USB drive has more than one FAT partition. Use a drive with one FAT volume.".into(),
        );
    }
    Ok(fat_volume(disk, parts))
}

fn fat_volume(disk: &Value, parts: &[Value]) -> Option<Destination> {
    let seq = disk["disk-seq"].as_u64()?;
    let size = disk["size"].as_u64()?;
    let disk_device = device_number(disk)?;
    if seq == 0 || size == 0 {
        return None;
    }
    let (device, part) = if parts.is_empty() {
        if disk["fstype"] != "vfat" || !disk["parttype"].is_null() {
            return None;
        }
        (disk, None)
    } else {
        if !disk["fstype"].is_null() {
            return None;
        }
        let device = parts.iter().find(|part| part["fstype"] == "vfat")?;
        if !device["parttype"].as_str().is_some_and(is_data) {
            return None;
        }
        let part = u32::try_from(device["partn"].as_u64()?).ok()?;
        if part == 0 || device["start"].as_u64()? == 0 || device["size"].as_u64()? == 0 {
            return None;
        }
        (device, Some(part))
    };
    let device = device_number(device)?;
    Some(Destination {
        volume: Volume { seq, part, device },
        disk_device,
        size,
        model: disk["model"].as_str().unwrap_or_default().to_owned(),
        serial: disk["serial"].as_str().unwrap_or_default().to_owned(),
        layout: ["start", "size", "uuid", "partuuid", "parttype"]
            .into_iter()
            .map(|field| disk[field].clone())
            .chain(parts.iter().flat_map(|part| {
                [
                    "partn", "start", "size", "uuid", "partuuid", "parttype", "fstype",
                ]
                .into_iter()
                .map(|field| part[field].clone())
            }))
            .collect(),
    })
}

fn device_number(device: &Value) -> Option<u64> {
    let dev = device["maj:min"].as_str()?;
    let (major, minor) = dev.split_once(':')?;
    let major = u64::from(major.parse::<u32>().ok()?);
    let minor = u64::from(minor.parse::<u32>().ok()?);
    // Linux's encoding of major:minor in stat(2)'s dev_t.
    Some(
        ((major & 0xffff_f000) << 32)
            | ((major & 0xfff) << 8)
            | ((minor & 0xffff_ff00) << 12)
            | (minor & 0xff),
    )
}

fn children(device: &Value) -> Option<&[Value]> {
    match device.get("children") {
        None => Some(&[]),
        Some(value) => value.as_array().map(Vec::as_slice),
    }
}

fn unused(device: &Value) -> bool {
    device["ro"] == false
        && device["mountpoints"]
            .as_array()
            .is_some_and(|mounts| mounts.iter().all(Value::is_null))
        && matches!(device.get("fstype"), Some(Value::Null | Value::String(_)))
        && device["fstype"] != "iso9660"
        && device["fstype"] != "udf"
}

fn is_efi(kind: &str) -> bool {
    kind.eq_ignore_ascii_case("c12a7328-f81f-11d2-ba4b-00a0c93ec93b")
        || mbr_type(kind) == Some(0xef)
}

fn is_data(kind: &str) -> bool {
    matches!(
        mbr_type(kind),
        Some(0x1 | 0x4 | 0x6 | 0x7 | 0xb | 0xc | 0xe | 0x83)
    ) || kind.eq_ignore_ascii_case("ebd0a0a2-b9e5-4433-87c0-68b6b72699c7")
        || kind.eq_ignore_ascii_case("0fc63daf-8483-4772-8e79-3d69d8477de4")
}

fn mbr_type(kind: &str) -> Option<u8> {
    let code = kind
        .strip_prefix("0x")
        .or_else(|| kind.strip_prefix("0X"))?;
    u8::from_str_radix(code, 16).ok()
}

const LOG_LIMIT: u64 = 8 * 1024 * 1024;
const EVENTS: usize = 100;
const COMMANDS: &[&str] = &[
    "/usr/libexec/adamite-live-image",
    "blkid",
    "bootc",
    "btrfs",
    "bwrap",
    "chroot",
    "cryptsetup",
    "dumpe2fs",
    "e2fsck",
    "efibootmgr",
    "mkfs.btrfs",
    "mkfs.ext4",
    "mkfs.ntfs",
    "mkfs.vfat",
    "mount",
    "nm-online",
    "nmcli",
    "ntfsresize",
    "partx",
    "resize2fs",
    "sfdisk",
    "skopeo",
    "systemctl",
    "systemd-cryptenroll",
    "udevadm",
    "umount",
    "wipefs",
];

const DIAGNOSTICS: &[&str] = &[
    "Installation source: Download",
    "Installation source: ThisStick",
    "Failure stage: Checking",
    "Failure stage: MakingRoom",
    "Failure stage: Copying",
    "Failure stage: SettingUp",
    "Failure stage: Finishing",
    "Input/output error",
    "No space left on device",
    "Cannot allocate memory",
    "Device or resource busy",
    "Permission denied",
    "Read-only file system",
    "Connection timed out",
    "Connection refused",
    "Network is unreachable",
    "manifest unknown",
    "failed its checksum",
    "couldn't be downloaded",
    "couldn't be reached",
    "no longer active",
    "no supported saved profile",
];

fn sanitize(log: &[u8], truncated: bool) -> String {
    // Emit only these fixed strings. Command arguments, failure details and arbitrary stdout/stderr
    // can contain secrets, names, identifiers, URLs and paths.
    let mut events = VecDeque::new();
    let mut omitted = truncated;
    let mut lines = log.split(|&byte| byte == b'\n');
    if truncated {
        lines.next();
    }
    for line in lines {
        let text = String::from_utf8_lossy(line);
        let diagnostic = DIAGNOSTICS.iter().copied().find(|word| text.contains(word));
        let event = if line.starts_with(b"FAILED: ") {
            diagnostic.or(Some("Installer reported a failure"))
        } else if let Some(command) = line.strip_prefix(b"> ") {
            let program = command
                .split(|&byte| byte == b' ')
                .next()
                .unwrap_or_default();
            COMMANDS
                .iter()
                .copied()
                .find(|name| name.as_bytes() == program)
        } else {
            diagnostic
        };
        if let Some(event) = event {
            if events.len() == EVENTS {
                events.pop_front();
                omitted = true;
            }
            events.push_back(event);
        }
    }
    let mut summary = format!(
        "Adamite installer {} diagnostics\nSource, commands and known errors only.\n",
        env!("CARGO_PKG_VERSION")
    );
    if omitted {
        summary.push_str("Some events omitted.\n");
    }
    if events.is_empty() {
        summary.push_str("No recognized events.\n");
    }
    for event in events {
        summary.push_str(event);
        summary.push('\n');
    }
    summary
}

fn save_on_volume(
    destination: &Destination,
    name: &str,
    contents: &[u8],
) -> Result<String, String> {
    let changed = |e| format!("Couldn't safely open the USB drive: {e}");
    let volume = &destination.volume;
    // An exclusive open of the whole disk fails if the kernel has it or a partition already
    // claimed (e.g. mounted in another namespace). Release the claim just before the mount.
    let disk = Volume {
        seq: volume.seq,
        part: None,
        device: destination.disk_device,
    };
    let exclusive = disk.open(O_EXCL).map_err(changed)?;
    let source = volume.open(0).map_err(changed)?;
    let mut directory = *b"/run/adamite-export-XXXXXX\0";
    // mkdtemp creates the root-owned 0700 directory atomically.
    if unsafe { mkdtemp(directory.as_mut_ptr().cast()) }.is_null() {
        return Err(format!(
            "Couldn't prepare the USB mount: {}",
            io::Error::last_os_error()
        ));
    }
    let directory = CStr::from_bytes_with_nul(&directory).unwrap();
    let base = Path::new(OsStr::from_bytes(directory.to_bytes()));
    let mountpoint = base.join("usb");
    let result = fs::create_dir(&mountpoint)
        .map_err(|e| format!("Couldn't prepare the USB mount: {e}"))
        .and_then(|()| {
            drop(exclusive);
            mount_and_save(volume, &source, &mountpoint, name, contents)
        });
    // rmdir does not follow a symlink or remove a mount which failed to unmount.
    let _ = fs::remove_dir(mountpoint);
    let _ = fs::remove_dir(base);
    result
}

fn mount_and_save(
    volume: &Volume,
    source: &File,
    mountpoint: &Path,
    name: &str,
    contents: &[u8],
) -> Result<String, String> {
    // Give the kernel the verified device node via its open descriptor, avoiding a second lookup
    // of the by-diskseq link during the mount.
    let source_path = CString::new(format!("/proc/self/fd/{}", source.as_raw_fd())).unwrap();
    let mount_path = CString::new(mountpoint.as_os_str().as_bytes()).unwrap();
    // Verify the mounted device before allowing a writable mount or creating a file.
    let mount_error = |e| format!("Couldn't mount the FAT USB drive: {e}");
    cvt(unsafe {
        mount(
            source_path.as_ptr(),
            mount_path.as_ptr(),
            c"vfat".as_ptr(),
            SAFE_MOUNT | MS_RDONLY,
            c"fmask=0177,dmask=0077".as_ptr(),
        )
    })
    .map_err(mount_error)?;
    let result = (|| {
        let root = File::open(mountpoint)?;
        volume.check_sequence(source)?;
        volume.open(0)?;
        let mountinfo = fs::read_to_string("/proc/self/mountinfo")?;
        if root.metadata()?.dev() != volume.device
            || !only_mount(&mountinfo, mountpoint.to_str().unwrap())
        {
            return Err(io::Error::other(
                "the USB device changed or is already mounted",
            ));
        }
        cvt(unsafe {
            mount(
                std::ptr::null(),
                mount_path.as_ptr(),
                std::ptr::null(),
                SAFE_MOUNT | MS_REMOUNT,
                std::ptr::null(),
            )
        })?;
        write_export(mountpoint, &root, name, contents)
    })()
    .map_err(|e| format!("Couldn't save to the USB drive: {e}"));

    match cvt(unsafe { umount2(mount_path.as_ptr(), UMOUNT_NOFOLLOW) }) {
        Ok(()) => result,
        Err(e) => {
            let error = format!("Couldn't unmount the USB drive: {e}. Do not remove it yet.");
            match result {
                Ok(_) => Err(error),
                Err(write_error) => Err(format!("{write_error}. {error}")),
            }
        }
    }
}

fn only_mount(mountinfo: &str, mountpoint: &str) -> bool {
    let entries = || {
        mountinfo.lines().filter_map(|line| {
            let mut fields = line.split_ascii_whitespace();
            let device = fields.nth(2)?;
            let path = fields.nth(1)?;
            Some((device, path))
        })
    };
    let Some((device, _)) = entries().find(|&(_, path)| path == mountpoint) else {
        return false;
    };
    entries().filter(|&(id, _)| id == device).count() == 1
}

fn write_export(mountpoint: &Path, root: &File, stem: &str, contents: &[u8]) -> io::Result<String> {
    for n in 1..=1000 {
        let name = if n == 1 {
            format!("{stem}.txt")
        } else {
            format!("{stem}-{n}.txt")
        };
        let path = mountpoint.join(&name);
        let mut file = match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
        {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        };
        let result = file
            .write_all(contents)
            .and_then(|()| file.sync_all())
            .and_then(|()| cvt(unsafe { syncfs(root.as_raw_fd()) }));
        drop(file);
        if let Err(error) = result {
            fs::remove_file(path)
                .and_then(|()| cvt(unsafe { syncfs(root.as_raw_fd()) }))
                .map_err(|cleanup| {
                    io::Error::other(format!(
                        "{error}; couldn't remove the incomplete export: {cleanup}"
                    ))
                })?;
            return Err(error);
        }
        return Ok(name);
    }
    Err(io::Error::other(
        "too many exports already exist on this drive",
    ))
}

fn cvt(result: c_int) -> io::Result<()> {
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

// Linux UAPI constants. The installer runs on Linux with a privileged live session.
const O_EXCL: c_int = 0o200;
const O_NONBLOCK: c_int = 0o4000;
const O_NOFOLLOW: c_int = 0o400000;
const BLKGETDISKSEQ: c_ulong = 0x8008_1280;
const MS_RDONLY: c_ulong = 1;
const SAFE_MOUNT: c_ulong = 2 | 4 | 8; // nosuid, nodev, noexec
const MS_REMOUNT: c_ulong = 32;
const UMOUNT_NOFOLLOW: c_int = 8;

unsafe extern "C" {
    fn ioctl(fd: c_int, request: c_ulong, ...) -> c_int;
    fn mkdtemp(template: *mut c_char) -> *mut c_char;
    fn mount(
        source: *const c_char,
        target: *const c_char,
        filesystem: *const c_char,
        flags: c_ulong,
        options: *const c_char,
    ) -> c_int;
    fn syncfs(fd: c_int) -> c_int;
    fn umount2(target: *const c_char, flags: c_int) -> c_int;
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn stick(seq: u64) -> Value {
        json!({
            "name": "sdb", "type": "disk", "tran": "usb", "ro": false,
            "disk-seq": seq, "fstype": null, "parttype": null, "mountpoints": [null],
            "maj:min": "8:16", "size": 512_000_000,
            "model": "Pocket Drive", "serial": "USB123",
            "children": [part(1, "vfat", "0x0C")]
        })
    }

    fn part(number: u32, fstype: &str, parttype: &str) -> Value {
        json!({
            "name": format!("sdb{number}"), "type": "part", "ro": false, "fstype": fstype,
            "parttype": parttype, "mountpoints": [null], "partn": number, "start": 2048,
            "maj:min": format!("8:{}", 16 + number), "size": 500_000_000, "uuid": "1234-ABCD"
        })
    }

    fn select(disks: &[Value]) -> Result<Destination, String> {
        select_destination(json!({"blockdevices": disks}).to_string().as_bytes(), 5)
    }

    #[test]
    fn accepts_small_partitioned_and_unpartitioned_fat_drives() {
        let mut disk = stick(7);
        let partitioned = select(&[disk.clone()]).unwrap();
        assert_eq!(partitioned.volume.path(), "/dev/disk/by-diskseq/7-part1");
        assert_eq!(
            partitioned.description(),
            "Pocket Drive, 512 MB (USB disk 7, partition 1)\nSerial: USB123"
        );

        disk.as_object_mut().unwrap().remove("children");
        disk["fstype"] = json!("vfat");
        let whole = select(&[disk]).unwrap();
        assert_eq!(whole.volume.path(), "/dev/disk/by-diskseq/7");
        assert!(partitioned != whole);
    }

    #[test]
    fn refuses_other_types_mounted_read_only_or_unverifiable_disks() {
        for (key, value) in [
            ("type", json!("rom")),
            ("type", json!("loop")),
            ("tran", json!("nvme")),
            ("tran", json!(null)),
            ("fstype", json!("iso9660")),
            ("fstype", json!("udf")),
            ("mountpoints", json!([null, "/run/initramfs/live"])),
            ("mountpoints", json!(["[SWAP]"])),
            ("mountpoints", json!(null)),
            ("ro", json!(true)),
            ("ro", json!(null)),
            ("disk-seq", json!(5)),
            ("disk-seq", json!(null)),
            ("maj:min", json!(null)),
            ("children", json!({})),
        ] {
            let mut disk = stick(7);
            disk[key] = value;
            assert!(select(&[disk]).is_err(), "{key}");
        }
        assert!(select_destination(b"{}", 5).is_err());
    }

    #[test]
    fn refuses_efi_iso_read_only_and_active_partitions() {
        let mut disk = stick(7);
        for (key, value) in [
            ("parttype", json!("0xef")),
            ("parttype", json!("C12A7328-F81F-11D2-BA4B-00A0C93EC93B")),
            ("parttype", json!(null)),
            ("parttype", json!("unknown")),
            ("ro", json!(true)),
            ("mountpoints", json!(["/mnt"])),
            ("mountpoints", json!(null)),
            ("fstype", json!("iso9660")),
            ("partn", json!(null)),
            ("partn", json!(0)),
            ("start", json!(null)),
            ("children", json!([{ "type": "crypt" }])),
        ] {
            disk["children"][0] = part(1, "vfat", "0xc");
            disk["children"][0][key] = value;
            assert!(select(&[disk.clone()]).is_err(), "{key}");
        }
        for sibling in [part(2, "vfat", "0xef"), part(2, "iso9660", "0x83")] {
            disk["children"] = json!([part(1, "vfat", "0xc"), sibling]);
            assert!(select(&[disk.clone()]).is_err());
        }
        disk["children"] = json!([part(1, "vfat", "0xc"), part(2, "ext4", "0x83")]);
        disk["children"][1]["mountpoints"] = json!(["/mnt"]);
        assert!(select(&[disk]).is_err());
    }

    #[test]
    fn refuses_ambiguous_destinations() {
        assert!(select(&[stick(7), stick(8)]).is_err());
        let mut disk = stick(7);
        disk["children"] = json!([part(1, "vfat", "0xc"), part(2, "vfat", "0x1")]);
        assert!(select(&[disk.clone()]).is_err());
        assert!(select(&[disk, stick(8)]).is_err());
        assert!(select(&[stick(5), stick(8)]).is_ok());
    }

    #[test]
    fn detects_replug_and_reformat_after_confirmation() {
        let mut disk = stick(7);
        let confirmed = select(&[disk.clone()]).unwrap();
        assert!(confirmed == select(&[disk.clone()]).unwrap());
        assert!(confirmed != select(&[stick(8)]).unwrap());
        disk["children"][0]["uuid"] = json!("4321-DCBA");
        assert!(confirmed != select(&[disk.clone()]).unwrap());
        disk["model"] = json!("Pocket\u{202e}\nDrive");
        let description = select(&[disk]).unwrap().description();
        assert!(description.starts_with("PocketDrive,"));
    }

    #[test]
    fn refuses_a_second_mount_of_the_volume() {
        let path = "/run/adamite-export-abc123/usb";
        let own = format!("10 9 8:17 / {path} ro - vfat /dev/sdb1 ro\n");
        assert!(only_mount(&own, path));
        assert!(!only_mount(&own, "/other"));
        let another = "11 9 8:17 / /elsewhere ro - vfat /dev/sdb1 ro\n";
        assert!(!only_mount(&(own + another), path));
    }

    #[test]
    fn sanitization_outputs_only_fixed_text() {
        let log = b"> fake supersecret\n\
                    > bootc --url https://user:secret@example.com\n\
                    > chroot /run/adamite-target chpasswd\n\
                    stderr: SERIAL-123 \xff\n\
                    error: /home/secret: Input/output error\n\
                    Failure stage: Copying\n\
                    FAILED: /home/person/fake-password\n\
                    > cryptsetup\tfoo\n\
                    > cryptsetup luksFormat --key-file=/some/path\n\
                    > bootc-other program\n";
        assert_eq!(
            sanitize(log, false),
            concat!(
                "Adamite installer ",
                env!("CARGO_PKG_VERSION"),
                " diagnostics\n",
                "Source, commands and known errors only.\n",
                "bootc\nchroot\nInput/output error\nFailure stage: Copying\nInstaller reported a failure\ncryptsetup\n"
            )
        );
    }

    #[test]
    fn diagnostics_keep_recent_events_and_skip_partial_lines() {
        let mut log = b"> chroot\n".to_vec();
        log.extend(b"> bootc x\n".repeat(EVENTS + 1));
        log.extend(b"FAILED: something private\n");
        let summary = sanitize(&log, true);
        assert!(summary.contains("Some events omitted."));
        assert!(summary.ends_with("Installer reported a failure\n"));
        assert_eq!(summary.matches("bootc\n").count(), EVENTS - 1);
        assert!(!summary.contains("chroot"));
        assert!(sanitize(b"> chroot\n", true).contains("No recognized events."));
    }
}
