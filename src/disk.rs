//! Which disks there are, and which of them may be erased.

use serde_json::Value;
use std::{fs, path::Path, process::Command};

/// The smallest disk to offer. Adamite takes 6 GB, and an update needs room for a second version.
pub const MIN_SIZE: u64 = 32_000_000_000;

/// The size as shops print it.
pub fn size(bytes: u64) -> String {
    let gb = bytes as f64 / 1e9;
    if gb >= 1000.0 {
        format!("{:.1} TB", gb / 1000.0)
    } else if gb < 1.0 {
        format!("{:.0} MB", gb * 1000.0)
    } else if gb < 10.0 {
        format!("{gb:.1} GB")
    } else {
        format!("{gb:.0} GB")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Internal,
    Usb,
    SdCard,
}

/// A disk that may be erased. The names come from the disk itself, so show them as plain text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Disk {
    /// The kernel's number for this disk. Every disk that is plugged in gets a new one, so unlike
    /// /dev/sda it never moves to another disk, and unlike a serial number it is never shared.
    pub(crate) seq: u64,
    pub size: u64,
    pub model: String,
    pub serial: String,
    pub kind: Kind,
    pub partitions: usize,
    pub windows: bool,
    pub parts: Vec<Part>,
}

/// A partition, as far as installing next to it needs to know.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Part {
    pub number: u32,
    /// In bytes from the start of the disk.
    pub start: u64,
    pub size: u64,
    pub fstype: String,
    /// Such as "EFI System" or "Microsoft basic data".
    pub kind: String,
    /// The name its filesystem has, such as "Windows". Often empty.
    pub label: String,
}

impl Disk {
    pub fn path(&self) -> String {
        format!("/dev/disk/by-diskseq/{}", self.seq)
    }

    pub fn partition(&self, number: u32) -> String {
        format!("{}-part{number}", self.path())
    }

    /// This disk as it is now. An installation that failed leaves other things on it.
    pub fn refreshed(&self) -> Option<Self> {
        list()
            .ok()?
            .into_iter()
            .find(|disk| self.is_same_device(disk))
    }

    fn is_same_device(&self, other: &Self) -> bool {
        let id = |disk: &Self| (disk.seq, disk.size, disk.model.clone(), disk.serial.clone());
        id(self) == id(other)
    }

    /// Whether this is still the disk the user chose, with the same things on it.
    pub fn is_unchanged(&self) -> Result<bool, String> {
        Ok(list()?.contains(self))
    }
}

/// The disks that may be erased.
pub fn list() -> Result<Vec<Disk>, String> {
    let output = Command::new("lsblk")
        .args(["--json", "--bytes", "--tree", "--output"])
        .arg("PATH,TYPE,SIZE,MODEL,SERIAL,TRAN,RO,DISK-SEQ,FSTYPE,PARTTYPENAME,MOUNTPOINTS,PARTN,START,LABEL")
        .output()
        .map_err(|e| format!("lsblk: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "lsblk: {}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    parse(&output.stdout, |path| {
        let name = Path::new(path).file_name().unwrap_or_default();
        fs::read_to_string(Path::new("/sys/block").join(name).join("device/type"))
            .is_ok_and(|kind| kind.trim() == "SD")
    })
}

fn parse(json: &[u8], is_sd_card: impl Fn(&str) -> bool) -> Result<Vec<Disk>, String> {
    let json: Value = serde_json::from_slice(json).map_err(|e| format!("lsblk: {e}"))?;
    let devices = json["blockdevices"].as_array().ok_or("lsblk: no list")?;
    Ok(devices
        .iter()
        .filter_map(|device| disk(device, &is_sd_card))
        .collect())
}

fn disk(device: &Value, is_sd_card: impl Fn(&str) -> bool) -> Option<Disk> {
    let text = |key: &str| device[key].as_str().unwrap_or_default().trim().to_owned();
    let path = text("path");
    let size = device["size"].as_u64()?;
    // What isn't clearly writable and unused isn't offered. The installer's own disk is in use, and a
    // second USB stick with an installer on it has iso9660.
    if text("type") != "disk"
        || path.starts_with("/dev/zram")
        || device["ro"] != false
        || size < MIN_SIZE
        || text("fstype") == "iso9660"
        || in_use(device)
    {
        return None;
    }
    let children = device["children"].as_array().map_or(&[][..], Vec::as_slice);
    Some(Disk {
        seq: device["disk-seq"].as_u64()?,
        size,
        model: text("model"),
        serial: text("serial"),
        kind: match text("tran").as_str() {
            "usb" => Kind::Usb,
            _ if is_sd_card(&path) => Kind::SdCard,
            _ => Kind::Internal,
        },
        partitions: children.len(),
        windows: children.iter().any(|part| {
            part["parttypename"] == "Microsoft reserved" || part["fstype"] == "BitLocker"
        }),
        parts: children.iter().filter_map(part).collect(),
    })
}

fn part(device: &Value) -> Option<Part> {
    let text = |key: &str| device[key].as_str().unwrap_or_default().to_owned();
    Some(Part {
        number: u32::try_from(device["partn"].as_u64()?).ok()?,
        // lsblk counts in sectors of 512 bytes, whatever the disk's own are.
        start: device["start"].as_u64()?.checked_mul(512)?,
        size: device["size"].as_u64()?,
        fstype: text("fstype"),
        kind: text("parttypename"),
        label: text("label"),
    })
}

/// Whether the disk, or anything on it, is mounted or used as swap.
fn in_use(device: &Value) -> bool {
    let mounted = device["mountpoints"]
        .as_array()
        .is_none_or(|m| m.iter().any(|m| !m.is_null()));
    mounted
        || device["children"]
            .as_array()
            .is_some_and(|c| c.iter().any(in_use))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn device(seq: u64) -> Value {
        json!({"path": "/dev/nvme0n1", "type": "disk", "size": 512_000_000_000u64, "model": " Fast SSD ",
            "serial": "S1", "tran": "nvme", "ro": false, "disk-seq": seq, "fstype": null,
            "parttypename": null, "mountpoints": []})
    }

    fn with(key: &str, value: Value) -> Value {
        let mut device = device(1);
        device[key] = value;
        device
    }

    fn part(fstype: &str, kind: &str, mountpoints: Value) -> Value {
        json!({"path": "/dev/nvme0n1p1", "type": "part", "fstype": fstype, "parttypename": kind,
            "mountpoints": mountpoints})
    }

    fn disks(devices: &[Value]) -> Vec<Disk> {
        let json = json!({ "blockdevices": devices }).to_string();
        parse(json.as_bytes(), |path| path.starts_with("/dev/mmcblk")).unwrap()
    }

    #[test]
    fn offers_an_empty_disk() {
        let disks = disks(&[device(7)]);
        assert_eq!(disks.len(), 1);
        assert_eq!(disks[0].path(), "/dev/disk/by-diskseq/7");
        assert_eq!(disks[0].partition(3), "/dev/disk/by-diskseq/7-part3");
        assert_eq!(
            (disks[0].model.as_str(), disks[0].kind),
            ("Fast SSD", Kind::Internal)
        );
        assert_eq!((disks[0].partitions, disks[0].windows), (0, false));
    }

    #[test]
    fn never_offers_what_must_not_be_erased() {
        for (key, value) in [
            ("type", json!("rom")),
            ("type", json!("loop")),
            ("path", json!("/dev/zram0")),
            ("ro", json!(true)),
            ("ro", json!(null)),
            ("size", json!(MIN_SIZE - 1)),
            ("size", json!(null)),
            ("fstype", json!("iso9660")),
            ("disk-seq", json!(null)),
            ("mountpoints", json!(["/run/install/repo"])),
            ("mountpoints", json!(["[SWAP]"])),
            ("mountpoints", json!(null)),
            (
                "children",
                json!([
                    part("vfat", "", json!([])),
                    part("ext4", "", json!(["/mnt"]))
                ]),
            ),
        ] {
            assert_eq!(disks(&[with(key, value.clone())]), [], "{key}: {value}");
        }
        // As with a stick that starts the ISO through a device mapper.
        let mut deep = part("exfat", "", json!([]));
        deep["children"] = json!([part("iso9660", "", json!(["/run/install/repo"]))]);
        assert_eq!(disks(&[with("children", json!([deep]))]), []);
    }

    #[test]
    fn says_what_is_on_a_disk() {
        let windows = json!([
            part("vfat", "EFI System", json!([null])),
            part("", "Microsoft reserved", json!([]))
        ]);
        assert!(disks(&[with("children", windows)])[0].windows);
        let locked = json!([part("BitLocker", "Microsoft basic data", json!([]))]);
        assert!(disks(&[with("children", locked)])[0].windows);
        let mut numbered = part("ntfs", "Microsoft basic data", json!([]));
        numbered["partn"] = json!(3);
        numbered["start"] = json!(2048);
        numbered["size"] = json!(1_000_000);
        assert_eq!(
            disks(&[with("children", json!([numbered]))])[0].parts,
            [Part {
                number: 3,
                start: 1_048_576,
                size: 1_000_000,
                fstype: "ntfs".into(),
                kind: "Microsoft basic data".into(),
                label: String::new(),
            }]
        );
        let linux = json!([part("btrfs", "Linux filesystem", json!([]))]);
        let linux = &disks(&[with("children", linux)])[0];
        assert_eq!((linux.partitions, linux.windows), (1, false));
        assert_eq!(disks(&[with("tran", json!("usb"))])[0].kind, Kind::Usb);
        let mut card = with("path", json!("/dev/mmcblk0"));
        card["tran"] = json!(null);
        assert_eq!(disks(&[card])[0].kind, Kind::SdCard);
    }

    #[test]
    fn tells_equal_disks_apart() {
        let chosen = &disks(&[device(1)])[0];
        assert!(disks(&[device(2), device(1)]).contains(chosen));
        // Unplugged, or plugged in again, or another one in its place.
        assert!(!disks(&[]).contains(chosen));
        assert!(!disks(&[device(2)]).contains(chosen));
        assert!(!disks(&[with("serial", json!("S2"))]).contains(chosen));
        // After a failed installation it's the same device, but not the same content.
        let half = &disks(&[with(
            "children",
            json!([part("vfat", "EFI System", json!([]))]),
        )])[0];
        assert!(half != chosen && half.is_same_device(chosen));
        assert!(!disks(&[device(2)])[0].is_same_device(chosen));
    }

    #[test]
    fn refuses_nonsense() {
        assert!(parse(b"", |_| false).is_err());
        assert!(parse(b"{}", |_| false).is_err());
    }
}
