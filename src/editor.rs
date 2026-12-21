//! Partitioning by hand. Changes are only planned here, and written to the disk when installing.

use crate::beside::MIB;
use crate::disk::{Disk, MIN_SIZE, Part, size};
use std::process::Command;

/// The partitions that can be made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fs {
    Btrfs,
    Ext4,
    Fat,
    Ntfs,
}

impl Fs {
    pub const ALL: [Self; 4] = [Self::Btrfs, Self::Ext4, Self::Fat, Self::Ntfs];

    pub fn name(self) -> &'static str {
        match self {
            Self::Btrfs => "btrfs",
            Self::Ext4 => "ext4",
            Self::Fat => "FAT",
            Self::Ntfs => "NTFS",
        }
    }

    /// The program and its arguments, without the partition.
    pub fn mkfs(self) -> (&'static str, &'static [&'static str]) {
        match self {
            Self::Btrfs => ("mkfs.btrfs", &["--force"]),
            Self::Ext4 => ("mkfs.ext4", &["-F", "-q"]),
            Self::Fat => ("mkfs.vfat", &["-F", "32"]),
            Self::Ntfs => ("mkfs.ntfs", &["--fast", "--force"]),
        }
    }
}

pub const LINUX: &str = "0FC63DAF-8483-4772-8E79-3D69D8477DE4";
pub const EFI: &str = "C12A7328-F81F-11D2-BA4B-00A0C93EC93B";
const MICROSOFT: &str = "EBD0A0A2-B9E5-4433-87C0-68B6B72699C7";
/// The smallest partition that can be made, and the smallest EFI partition.
pub const MIN_PART: u64 = 100 * MIB;

/// A partition as it will be.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Slot {
    /// Its number now. None if it's made when installing.
    pub number: Option<u32>,
    /// In bytes, whole MiB for new ones. A partition never moves, it only gets smaller or larger.
    pub start: u64,
    pub size: u64,
    /// Made with this filesystem when installing, which erases it. Adamite's is always btrfs.
    pub format: Option<Fs>,
}

/// The partitions as they will be. Adamite's and the EFI partition are found by where they start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Layout {
    seq: u64,
    disk_size: u64,
    /// The partitions as they are now.
    was: Vec<Part>,
    pub new_table: bool,
    /// By where they start.
    pub slots: Vec<Slot>,
    pub root: Option<u64>,
    pub esp: Option<u64>,
    home: Option<u64>,
}

/// One line of the list: a partition, or free space.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Item {
    Slot(usize),
    Free { start: u64, size: u64 },
}

/// A change to the disk, in the order in which they are made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Op {
    /// An empty GPT partition table.
    NewTable,
    Delete(u32),
    /// The filesystem changes with it, unless it's formatted afterwards.
    Resize {
        number: u32,
        size: u64,
        fstype: Option<String>,
        grow: bool,
    },
    SetType {
        number: u32,
        kind: &'static str,
    },
    Create {
        start: u64,
        size: u64,
        kind: &'static str,
    },
    /// Adamite's gets the label "adamite".
    Format {
        start: u64,
        fs: Fs,
        root: bool,
    },
}

impl Layout {
    pub fn new(disk: &Disk) -> Self {
        let mut was = disk.parts.clone();
        was.sort_by_key(|p| p.start);
        Self {
            seq: disk.seq,
            disk_size: disk.size,
            slots: was
                .iter()
                .map(|p| Slot {
                    number: Some(p.number),
                    start: p.start,
                    size: p.size,
                    format: None,
                })
                .collect(),
            esp: was.iter().find(|p| p.kind == "EFI System").map(|p| p.start),
            was,
            new_table: false,
            root: None,
            home: None,
        }
    }

    /// The EFI partition chosen, if it's one that's already there and keeps what's on it.
    pub fn kept_esp(&self) -> Option<u32> {
        let start = self.esp.filter(|_| !self.new_table)?;
        let slot = self.slots.iter().find(|s| s.start == start)?;
        slot.number.filter(|_| slot.format.is_none())
    }

    pub fn is_for(&self, disk: &Disk) -> bool {
        self.seq == disk.seq
    }

    /// What the partition is now, if it was there already.
    pub fn part(&self, slot: &Slot) -> Option<&Part> {
        let number = slot.number?;
        self.was.iter().find(|p| p.number == number)
    }

    /// GPT keeps the first and last MiB for itself.
    fn end(&self) -> u64 {
        (self.disk_size.saturating_sub(MIB)) / MIB * MIB
    }

    /// The partitions and free spaces, from the start of the disk. Free space smaller than a
    /// partition can be is left out.
    pub fn items(&self) -> Vec<Item> {
        let mut items = Vec::new();
        let mut from = MIB;
        for (i, slot) in self.slots.iter().enumerate() {
            let to = slot.start / MIB * MIB;
            if to.saturating_sub(from) >= MIN_PART {
                items.push(Item::Free {
                    start: from,
                    size: to - from,
                });
            }
            items.push(Item::Slot(i));
            from = from.max((slot.start + slot.size).div_ceil(MIB) * MIB);
        }
        let end = self.end();
        if end.saturating_sub(from) >= MIN_PART {
            items.push(Item::Free {
                start: from,
                size: end - from,
            });
        }
        items
    }

    /// How large a partition can get: up to the next one, or the end.
    pub fn max_size(&self, i: usize) -> u64 {
        let slot = &self.slots[i];
        let next = self.slots.get(i + 1).map_or(self.end(), |s| s.start);
        next.saturating_sub(slot.start) / MIB * MIB
    }

    /// The filesystem it has, or will have.
    pub fn fstype(&self, slot: &Slot) -> String {
        match slot.format {
            Some(fs) => fs.name().into(),
            None => self.part(slot).map_or(String::new(), |p| p.fstype.clone()),
        }
    }

    pub fn is_root(&self, slot: &Slot) -> bool {
        self.root == Some(slot.start)
    }

    pub fn is_esp(&self, slot: &Slot) -> bool {
        self.esp == Some(slot.start)
    }

    pub fn can_be_esp(&self, slot: &Slot) -> bool {
        matches!(self.fstype(slot).as_str(), "vfat" | "FAT")
    }

    pub fn is_home(&self, slot: &Slot) -> bool {
        self.home == Some(slot.start)
    }

    pub fn can_be_home(&self, slot: &Slot) -> bool {
        !self.is_root(slot)
            && !self.is_esp(slot)
            && slot.format.is_none()
            && self.part(slot).is_some_and(|part| {
                part.start == slot.start
                    && part.size == slot.size
                    && matches!(part.fstype.as_str(), "ext4" | "btrfs")
            })
    }

    pub fn set_home(&mut self, start: Option<u64>) {
        if start.is_none()
            || self
                .slots
                .iter()
                .any(|slot| start == Some(slot.start) && self.can_be_home(slot))
        {
            self.home = start;
        }
    }

    pub fn home_partition(&self) -> Option<&Part> {
        self.slots
            .iter()
            .find(|slot| self.is_home(slot) && self.can_be_home(slot))
            .and_then(|slot| self.part(slot))
    }

    /// Erases the partition table, and everything with it.
    pub fn new_table(&mut self) {
        self.new_table = true;
        self.slots.clear();
        self.root = None;
        self.esp = None;
        self.home = None;
    }

    pub fn delete(&mut self, i: usize) {
        let slot = self.slots.remove(i);
        if self.is_root(&slot) {
            self.root = None;
        }
        if self.is_esp(&slot) {
            self.esp = None;
        }
        if self.is_home(&slot) {
            self.home = None;
        }
    }

    /// A new partition. `fs` None makes it Adamite's.
    pub fn create(&mut self, start: u64, size: u64, fs: Option<Fs>, esp: bool) {
        let slot = Slot {
            number: None,
            start,
            size: size / MIB * MIB,
            format: Some(fs.unwrap_or(Fs::Btrfs)),
        };
        self.slots.push(slot);
        self.slots.sort_by_key(|s| s.start);
        if fs.is_none() {
            self.set_root(start);
        }
        if esp {
            self.esp = Some(start);
        }
    }

    pub fn resize(&mut self, i: usize, size: u64) {
        if self.is_home(&self.slots[i]) {
            return;
        }
        let max = self.max_size(i);
        self.slots[i].size = (size / MIB * MIB).min(max);
    }

    /// Adamite goes here, which erases it. The one that was chosen before stays as it was.
    pub fn set_root(&mut self, start: u64) {
        if self.home == Some(start) {
            return;
        }
        if let Some(old) = self.root.take()
            && let Some(slot) = self.slots.iter_mut().find(|s| s.start == old)
            && slot.number.is_some()
        {
            slot.format = None;
        }
        if let Some(slot) = self.slots.iter_mut().find(|s| s.start == start) {
            slot.format = Some(Fs::Btrfs);
            self.root = Some(start);
            if self.esp == Some(start) {
                self.esp = None;
            }
        }
    }

    pub fn set_esp(&mut self, start: u64) {
        if self.home != Some(start) {
            self.esp = Some(start);
        }
    }

    /// The first thing that keeps Adamite from being installed.
    pub fn check(&self) -> Result<(), &'static str> {
        let root = self
            .slots
            .iter()
            .find(|s| self.is_root(s))
            .ok_or("Choose a partition for Adamite, or make one in free space.")?;
        if root.size < MIN_SIZE {
            return Err("Adamite's partition needs at least 32 GB.");
        }
        let esp = self
            .slots
            .iter()
            .find(|s| self.is_esp(s))
            .ok_or("Make an EFI partition of at least 100 MB with FAT, or choose one.")?;
        if !self.can_be_esp(esp) {
            return Err("The EFI partition has to be FAT.");
        }
        if self.home.is_some() && self.home_partition().is_none() {
            return Err("Choose a separate, unchanged ext4 or Btrfs partition for /home.");
        }
        Ok(())
    }

    pub fn changed(&self) -> bool {
        self.home.is_some() || self.new_table || !self.ops().is_empty()
    }

    /// The changes, in the order in which they are made.
    pub fn ops(&self) -> Vec<Op> {
        let mut ops = Vec::new();
        if self.new_table {
            ops.push(Op::NewTable);
        } else {
            for part in &self.was {
                if !self.slots.iter().any(|s| s.number == Some(part.number)) {
                    ops.push(Op::Delete(part.number));
                }
            }
            let mut resizes: Vec<Op> = self
                .slots
                .iter()
                .filter_map(|slot| {
                    let part = self.part(slot)?;
                    (slot.size != part.size).then(|| Op::Resize {
                        number: part.number,
                        size: slot.size,
                        fstype: slot.format.is_none().then(|| part.fstype.clone()),
                        grow: slot.size > part.size,
                    })
                })
                .collect();
            // Smaller first, which may make room.
            resizes.sort_by_key(|op| matches!(op, Op::Resize { grow: true, .. }));
            ops.extend(resizes);
            for slot in &self.slots {
                let Some(part) = self.part(slot) else {
                    continue;
                };
                let kind = if self.is_root(slot) {
                    LINUX
                } else if self.is_esp(slot) {
                    EFI
                } else {
                    continue;
                };
                let now = if part.kind == "EFI System" { EFI } else { "" };
                if !(kind == EFI && now == EFI)
                    && !(kind == LINUX && part.kind == "Linux filesystem")
                {
                    ops.push(Op::SetType {
                        number: part.number,
                        kind,
                    });
                }
            }
        }
        for slot in self.slots.iter().filter(|s| s.number.is_none()) {
            let kind = if self.is_esp(slot) {
                EFI
            } else {
                match slot.format {
                    Some(Fs::Fat | Fs::Ntfs) => MICROSOFT,
                    _ => LINUX,
                }
            };
            ops.push(Op::Create {
                start: slot.start,
                size: slot.size,
                kind,
            });
        }
        for slot in &self.slots {
            if let Some(fs) = slot.format {
                ops.push(Op::Format {
                    start: slot.start,
                    fs,
                    root: self.is_root(slot),
                });
            }
        }
        ops
    }

    /// The changes in plain words, for the last page before installing.
    pub fn describe(&self) -> Vec<String> {
        let name = |number: u32| {
            let part = self.was.iter().find(|p| p.number == number);
            let label = part
                .map(|p| {
                    if p.label.is_empty() {
                        p.kind.as_str()
                    } else {
                        p.label.as_str()
                    }
                })
                .filter(|l| !l.is_empty())
                .map_or(String::new(), |l| format!(" ({l})"));
            format!("partition {number}{label}")
        };
        self.ops()
            .iter()
            .filter_map(|op| {
                Some(match op {
                    Op::NewTable => "Erase the partition table, and everything on the disk".into(),
                    Op::Delete(n) => format!("Delete {}", name(*n)),
                    Op::Resize {
                        number,
                        size: to,
                        grow,
                        ..
                    } => {
                        let from = self.was.iter().find(|p| p.number == *number)?.size;
                        let how = if *grow { "larger" } else { "smaller" };
                        format!(
                            "Make {} {how}, from {} to {}",
                            name(*number),
                            size(from),
                            size(*to)
                        )
                    }
                    Op::SetType { .. } | Op::Create { .. } => return None,
                    Op::Format { start, fs, root } => {
                        let slot = self.slots.iter().find(|s| s.start == *start)?;
                        let what = if *root {
                            "for Adamite".into()
                        } else if self.is_esp(slot) {
                            "for EFI".into()
                        } else {
                            format!("with {}", fs.name())
                        };
                        match slot.number {
                            Some(n) => format!("Erase {} and format it {what}", name(n)),
                            None => format!("Make a {} partition {what}", size(slot.size)),
                        }
                    }
                })
            })
            .chain(self.home_partition().map(|home| {
                format!(
                    "Reuse {} for /home without formatting it",
                    name(home.number)
                )
            }))
            .collect()
    }
}

/// How small a partition's filesystem can get, with 1 GB to spare.
pub fn min_size(partition: &str, fstype: &str) -> Result<u64, String> {
    let used = match fstype {
        "ntfs" => crate::beside::ntfs_min(partition)?,
        "ext4" => {
            let said = run("resize2fs", &["-P", partition])?;
            let blocks = number_after(&said, "minimum size of the filesystem:")
                .ok_or("resize2fs didn't say how small it can get.")?;
            let block = number_after(&run("dumpe2fs", &["-h", partition])?, "Block size:")
                .ok_or("dumpe2fs didn't say the block size.")?;
            blocks * block
        }
        "btrfs" => {
            let dir = "/run/adamite-look";
            std::fs::create_dir_all(dir).map_err(|e| format!("{dir}: {e}"))?;
            run("mount", &["-o", "ro", partition, dir])?;
            let said = run("btrfs", &["inspect-internal", "min-dev-size", dir]);
            let _ = run("umount", &[dir]);
            said?
                .split_whitespace()
                .next()
                .and_then(|n| n.parse().ok())
                .ok_or("btrfs didn't say how small it can get.")?
        }
        "" => return Err("Partitions without a filesystem can't be resized.".into()),
        other => return Err(format!("{other} partitions can't be resized.")),
    };
    Ok((used + 1_000_000_000).div_ceil(MIB) * MIB)
}

fn run(program: &str, args: &[&str]) -> Result<String, String> {
    let out = Command::new(program)
        .args(args)
        .env("LC_ALL", "C.UTF-8")
        .output()
        .map_err(|e| format!("{program}: {e}"))?;
    let said =
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    if out.status.success() {
        Ok(said)
    } else {
        Err(said.trim().to_owned())
    }
}

fn number_after(said: &str, before: &str) -> Option<u64> {
    said.split(before)
        .nth(1)?
        .split_whitespace()
        .next()?
        .parse()
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::disk::Kind;

    const GB: u64 = 1_000_000_000;

    fn part(number: u32, start: u64, size: u64, fstype: &str, kind: &str) -> Part {
        Part {
            number,
            start,
            size,
            fstype: fstype.into(),
            kind: kind.into(),
            label: String::new(),
        }
    }

    /// Windows on a 512 GB disk.
    fn windows() -> Disk {
        Disk {
            seq: 1,
            size: 512 * GB,
            model: String::new(),
            serial: String::new(),
            kind: Kind::Internal,
            partitions: 4,
            windows: true,
            parts: vec![
                part(1, MIB, 100 * MIB, "vfat", "EFI System"),
                part(2, 101 * MIB, 16 * MIB, "", "Microsoft reserved"),
                part(3, 117 * MIB, 510 * GB, "ntfs", "Microsoft basic data"),
                part(
                    4,
                    117 * MIB + 510 * GB,
                    GB,
                    "ntfs",
                    "Windows recovery environment",
                ),
            ],
        }
    }

    #[test]
    fn plans_changes_in_order() {
        let mut layout = Layout::new(&windows());
        assert!(!layout.changed());
        assert_eq!(layout.esp, Some(MIB), "Windows' EFI partition is used");
        assert_eq!(
            layout.check(),
            Err("Choose a partition for Adamite, or make one in free space.")
        );
        layout.delete(3);
        layout.resize(2, 200 * GB);
        let Some(&Item::Free { start, size }) = layout.items().last() else {
            panic!("no free space at the end: {:?}", layout.items());
        };
        layout.create(start, size, None, false);
        assert_eq!(layout.check(), Ok(()));
        let ops = layout.ops();
        assert_eq!(ops[0], Op::Delete(4));
        assert!(
            matches!(&ops[1], Op::Resize { number: 3, grow: false, fstype: Some(f), .. } if f == "ntfs")
        );
        assert!(matches!(ops[2], Op::Create { kind: LINUX, .. }));
        assert_eq!(
            ops[3],
            Op::Format {
                start,
                fs: Fs::Btrfs,
                root: true
            }
        );
        assert_eq!(ops.len(), 4);
        let words = layout.describe();
        assert_eq!(
            words[0],
            "Delete partition 4 (Windows recovery environment)"
        );
        assert!(
            words[1].starts_with(
                "Make partition 3 (Microsoft basic data) smaller, from 510 GB to 200 GB"
            )
        );
        assert!(words[2].ends_with("partition for Adamite"), "{words:?}");
    }

    #[test]
    fn uses_an_existing_partition() {
        let mut layout = Layout::new(&windows());
        layout.set_root(117 * MIB);
        let ops = layout.ops();
        assert_eq!(
            ops[0],
            Op::SetType {
                number: 3,
                kind: LINUX
            }
        );
        assert_eq!(
            ops[1],
            Op::Format {
                start: 117 * MIB,
                fs: Fs::Btrfs,
                root: true
            }
        );
        // Choosing another one leaves the first as it was.
        layout.set_root(117 * MIB + 510 * GB);
        assert_eq!(layout.slots[2].format, None);
        assert_eq!(
            layout.check(),
            Err("Adamite's partition needs at least 32 GB.")
        );
    }

    #[test]
    fn reuses_home_without_scheduling_partition_changes() {
        let mut disk = windows();
        disk.parts[3].fstype = "ext4".into();
        let mut layout = Layout::new(&disk);
        let home = layout.slots[3].start;
        layout.set_root(layout.slots[2].start);
        let without_home = layout.ops();

        layout.set_home(Some(home));
        assert_eq!(layout.home_partition(), Some(&disk.parts[3]));
        assert_eq!(layout.check(), Ok(()));
        assert_eq!(layout.ops(), without_home);
        assert_eq!(
            layout.describe().last().unwrap(),
            "Reuse partition 4 (Windows recovery environment) for /home without formatting it"
        );
        layout.resize(3, 200 * MIB);
        layout.set_root(home);
        layout.set_esp(home);
        assert_eq!(layout.ops(), without_home);

        layout.set_home(None);
        layout.resize(3, 200 * MIB);
        layout.set_home(Some(home));
        assert!(
            layout.home_partition().is_none(),
            "a resized partition cannot be reused"
        );

        let mut layout = Layout::new(&disk);
        layout.set_home(Some(home));
        layout.delete(3);
        assert!(layout.home.is_none());
        let mut layout = Layout::new(&disk);
        layout.set_home(Some(home));
        layout.new_table();
        assert!(layout.home.is_none());
    }

    #[test]
    fn starts_over() {
        let mut layout = Layout::new(&windows());
        layout.new_table();
        assert_eq!(
            layout.items(),
            vec![Item::Free {
                start: MIB,
                size: 512 * GB / MIB * MIB - 2 * MIB
            }]
        );
        layout.create(MIB, 512 * MIB, Some(Fs::Fat), true);
        let Some(&Item::Free { start, size }) = layout.items().last() else {
            panic!()
        };
        assert_eq!(start, 513 * MIB);
        layout.create(start, size, None, false);
        assert_eq!(layout.check(), Ok(()));
        let ops = layout.ops();
        assert_eq!(ops[0], Op::NewTable);
        assert_eq!(
            ops[1],
            Op::Create {
                start: MIB,
                size: 512 * MIB,
                kind: EFI
            }
        );
        assert!(matches!(ops[2], Op::Create { kind: LINUX, .. }));
        assert_eq!(
            ops[3],
            Op::Format {
                start: MIB,
                fs: Fs::Fat,
                root: false
            }
        );
        assert_eq!(ops.len(), 5);
        assert_eq!(layout.describe()[1], "Make a 537 MB partition for EFI");
    }

    #[test]
    fn reads_sizes() {
        assert_eq!(
            number_after(
                "Estimated minimum size of the filesystem: 1234\n",
                "minimum size of the filesystem:"
            ),
            Some(1234)
        );
        assert_eq!(
            number_after(
                "Block count: 5\nBlock size:               4096\n",
                "Block size:"
            ),
            Some(4096)
        );
    }
}
