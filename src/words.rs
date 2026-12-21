//! The pages and what they say, the same in every interface.

use std::time::Duration;

use crate::beside::Beside;
use crate::disk::{Disk, Kind, size};
use crate::editor::{Fs, Item as Piece, Layout};
use crate::install::How;
use crate::network::Wifi;

/// How long the last button has to be held. A stray tap must not erase a disk.
pub const HOLD: Duration = Duration::from_secs(2);

pub const INTRO: &str = "Install Adamite on a whole disk or next to another system, or recover an existing installation. \
     Nothing changes before you have answered a few questions and confirmed the last one.";
pub const WAIT: &str =
    "This takes a few minutes. Don't turn off the device or take out the USB stick.";
pub const TAKE_OUT: &str = "Press Restart, and take out the USB stick as soon as the screen turns black. Next to another \
     system, choose it or Adamite in the menu that shows when the device starts.";
pub const KEEP_KEY: &str = "Write it down or take a photo of it, and keep it somewhere safe. Adamite asks for it when the TPM \
     chip doesn't unlock the disk, for example after a firmware update or in another device. Without \
     it, your files are lost then.";
pub const KEY_SAVED: &str = "I’ve saved my recovery key somewhere safe.";
pub const SAVE_KEY: &str = "The recovery key will be saved as plain text. Anyone with this file can unlock your disk. Keep the drive safe.";
pub const SAVE_LOG: &str = "The log includes installation steps and known errors. It leaves out passwords, recovery keys and device identifiers.";
pub const REMEMBER_WIFI: &str =
    "Save the current Wi-Fi connection and its password in Adamite and reconnect automatically.";
pub const NOTHING_YET: &str = "Nothing has been installed. You can start again at any time.";
pub const OFFLINE: &str =
    "Install from this USB stick instead of downloading. Experimental, but works offline.";
pub const ENCRYPT: &str = "Encrypt Adamite. This device's TPM chip unlocks it when it starts, so nobody who takes the \
     disk out can read your files. You get a recovery key at the end.";
pub const REUSE_HOME: &str = "Reuse for /home";
pub const NO_WIFI: &str =
    "No Wi-Fi networks found. Connect a cable, or go on without the internet.";
pub const NO_DISK: &str =
    "No disk that Adamite can use. It needs one with at least 32 GB that can be erased.";
/// The ways to use the installer, and how.
pub const CONTROLS: [[&str; 2]; 3] = [
    ["Touch", "Tap what you want. A keyboard opens for typing."],
    [
        "Controller",
        "Move with the D-pad, choose with A, go back with B.",
    ],
    [
        "Keyboard",
        "Move with Tab and the arrow keys, choose with Enter.",
    ],
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Welcome,
    Network,
    Keyboard,
    TimeZone,
    Disk,
    Space,
    /// Partitioning by hand, after Space. Not counted as a question of its own.
    Partitions,
    /// How much room Adamite gets next to Windows, after Space. Not counted either.
    Size,
    User,
    Confirm,
    Installing,
    Done,
    Failed,
}

impl Page {
    /// The questions, in their order.
    pub const QUESTIONS: [Self; 8] = [
        Self::Welcome,
        Self::Network,
        Self::Keyboard,
        Self::TimeZone,
        Self::Disk,
        Self::Space,
        Self::User,
        Self::Confirm,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Self::Welcome => "Install Adamite",
            Self::Network => "Internet",
            Self::Keyboard => "Physical keyboard",
            Self::TimeZone => "Time zone",
            Self::Disk => "Disk",
            Self::Space => "Installation and recovery",
            Self::Partitions => "Partitions",
            Self::Size => "Room for Adamite",
            Self::User => "Your user",
            Self::Confirm => "Ready to install",
            Self::Installing => "Installing Adamite",
            Self::Done => "Adamite is installed",
            Self::Failed => "Adamite wasn't installed",
        }
    }

    /// What the page is for, where that takes more than its title.
    pub fn about(self) -> &'static str {
        match self {
            Self::Network => {
                "Connecting is recommended, but not necessary. With the internet, the newest Adamite is downloaded \
                 while installing. Without it, Adamite is copied from this USB stick instead."
            }
            Self::Keyboard => {
                "Only for a keyboard that you connect or that's built in. The touch keyboard doesn't change."
            }
            Self::TimeZone => "Choose a city near you, with the same time.",
            Self::Disk => "Choose the disk to install to or recover.",
            Self::Space => {
                "Choose how to install or recover Adamite. The options depend on what's on the disk."
            }
            Self::Partitions => {
                "Choose a partition or free space, then what to do with it. Nothing changes before you install."
            }
            Self::Size => {
                "Move the slider to choose how much room Adamite gets. The rest stays as it is."
            }
            _ => "",
        }
    }

    pub fn name(self) -> String {
        format!("{self:?}")
    }

    pub fn step(self, by: isize) -> Option<Self> {
        let here = Self::QUESTIONS.iter().position(|page| *page == self)?;
        Self::QUESTIONS.get(here.checked_add_signed(by)?).copied()
    }
}

pub fn operation_title(page: Page, how: Option<&How>) -> &'static str {
    if matches!(how, Some(How::Recover(_))) {
        match page {
            Page::Confirm => return "Review recovery",
            Page::Installing => return "Recovering the system",
            Page::Done => return "Recovery complete",
            Page::Failed => return "Recovery failed",
            _ => {}
        }
    }
    page.title()
}

pub fn done_words(how: Option<&How>) -> &'static str {
    if matches!(how, Some(How::Recover(_))) {
        "Restart and remove the installer USB drive as the screen goes black. Check that the system starts normally."
    } else {
        TAKE_OUT
    }
}

#[derive(Clone, Copy)]
pub enum Edit {
    /// In the free space that starts here.
    Create(u64),
    /// The partition at this index.
    Resize(usize),
}

/// What a new partition can be: its name, its filesystem (None for Adamite's), and whether it's for EFI.
pub const KINDS: [(&str, Option<Fs>, bool); 6] = [
    ("Adamite", None, false),
    ("EFI", Some(Fs::Fat), true),
    ("btrfs", Some(Fs::Btrfs), false),
    ("ext4", Some(Fs::Ext4), false),
    ("FAT", Some(Fs::Fat), false),
    ("NTFS", Some(Fs::Ntfs), false),
];

pub const SECURE_BOOT: &str = "Secure Boot is on, and this device doesn't trust Adamite's key. After installing, it \
    won't start Adamite until you turn Secure Boot off in the firmware settings.";

/// A disk in one line. The end of the serial number tells two equal ones apart.
pub fn describe(disk: &Disk) -> String {
    let model = if disk.model.is_empty() {
        "Disk without a name"
    } else {
        &disk.model
    };
    let kind = match disk.kind {
        Kind::Internal => "internal",
        Kind::Usb => "USB",
        Kind::SdCard => "SD card",
    };
    let serial: Vec<char> = disk.serial.chars().collect();
    let end: String = serial[serial.len().saturating_sub(6)..].iter().collect();
    let serial = if end.is_empty() {
        String::new()
    } else {
        format!(", serial number …{end}")
    };
    format!("{model}, {}, {kind}{serial}", size(disk.size))
}

pub fn contents(disk: &Disk) -> String {
    let has = |types: &[&str]| {
        disk.parts
            .iter()
            .any(|p| types.contains(&p.fstype.as_str()))
    };
    let mut found = Vec::new();
    if disk.windows {
        found.push("Windows");
    }
    if has(&["ext4", "btrfs", "xfs", "f2fs"]) {
        found.push("Linux");
    }
    if has(&["crypto_LUKS"]) {
        found.push("an encrypted partition");
    }
    match (found.as_slice(), disk.partitions) {
        ([], 0) => "Empty".into(),
        ([], 1) => "Has 1 partition on it".into(),
        ([], n) => format!("Has {n} partitions on it"),
        ([one], _) => format!("Has {one} on it"),
        ([first @ .., last], _) => format!("Has {} and {last} on it", first.join(", ")),
    }
}

/// The way with the most room, in the list of ways to install.
pub fn room_words(way: &Beside, spent: u64) -> (String, String) {
    let name = way.next_to.as_deref().unwrap_or("Windows");
    match way.shrink {
        Some(_) => (
            format!("Next to {name}"),
            format!(
                "{name} gets smaller, and you choose how much room Adamite gets: up to {}.",
                size(way.size - spent)
            ),
        ),
        None => (
            "In the free space".into(),
            format!(
                "Up to {} for Adamite. Nothing else on the disk changes.",
                size(way.size - spent)
            ),
        ),
    }
}

/// A way to install, in a heading and a line, for the summary.
pub fn beside_words(disk: Option<&Disk>, way: &Beside, spent: u64) -> (String, String) {
    let adamite = size(way.size - spent);
    match way.shrink {
        Some((number, keeps)) => {
            let was = disk
                .and_then(|d| d.parts.iter().find(|p| p.number == number))
                .map_or(String::new(), |p| format!(" from {}", size(p.size)));
            let name = way.next_to.as_deref().unwrap_or("Windows");
            (
                format!("Next to {name}, with {adamite} for Adamite"),
                format!("{name} shrinks{was} to {}.", size(keeps)),
            )
        }
        None => (
            format!("In the free space, with {adamite} for Adamite"),
            "Nothing else on the disk changes.".into(),
        ),
    }
}

/// A way to install, in the list of them.
pub fn how_words(disk: &Disk, how: &How, spent: u64) -> (String, String) {
    match how {
        How::Recover(action) => action.words(),
        How::Beside(way) => room_words(way, spent),
        How::Manual(_) => (
            "Change the partitions yourself".into(),
            "Delete, make and resize partitions, and choose where Adamite goes. Nothing changes before \
             you install."
                .into(),
        ),
        How::Erase => (
            "Erase the whole disk".into(),
            if disk.windows {
                format!(
                    "Adamite gets all {}. Windows and everything else on it is lost.",
                    size(disk.size)
                )
            } else {
                format!(
                    "Adamite gets all {}. Everything on it is lost.",
                    size(disk.size)
                )
            },
        ),
    }
}

/// What gets smaller for Adamite, if anything does.
pub fn smaller(how: Option<&How>) -> Option<&str> {
    match how {
        Some(How::Beside(way)) if way.shrink.is_some() => {
            Some(way.next_to.as_deref().unwrap_or("Windows"))
        }
        _ => None,
    }
}

pub fn reuses_home(how: Option<&How>) -> bool {
    matches!(how, Some(How::Manual(layout)) if layout.home_partition().is_some())
}

pub fn encryption_words(how: Option<&How>, encrypts: bool) -> &'static str {
    if reuses_home(how) {
        "None. The reused /home partition stays unencrypted. Adamite will also be installed without encryption."
    } else if encrypts {
        "With this device's TPM chip, and a recovery key you get at the end."
    } else {
        "None. Anyone who has the disk can read your files."
    }
}

fn add_home_requirements(words: &mut String, layout: &Layout) {
    if let Some(home) = layout.home_partition() {
        words.push_str(
            "\nUse the existing home folder's username and numeric user and group IDs (UID and GID). \
             Adamite keeps its ownership.",
        );
        if home.fstype == "btrfs" {
            words.push_str(" The home folder must be in the Btrfs partition's default subvolume.");
        }
    }
}

pub fn partition_note(layout: &Layout) -> String {
    let mut words = layout
        .check()
        .err()
        .unwrap_or("Ready. Choose Next to go on.")
        .to_owned();
    add_home_requirements(&mut words, layout);
    words
}

/// The last warning, and what the last button says.
pub fn last_words(how: Option<&How>, disk: Option<&Disk>) -> (String, String) {
    if let Some(How::Recover(action)) = how {
        return (action.words().1, "Hold to start recovery".into());
    }
    if let Some(name) = smaller(how) {
        let mut words = format!(
            "{name} will be made smaller. Back up your files first: if the power goes off meanwhile, \
             they can be lost."
        );
        if name == "Windows" {
            words.push_str(" Windows checks its disk once when it starts next, which is normal.");
        }
        return (words, format!("Hold to make {name} smaller and install"));
    }
    let (erased, hold) = match how {
        Some(How::Beside(_)) => ("Nothing else on this disk changes.", "Hold to install"),
        Some(How::Manual(_)) => (
            "The partitions change as listed below. What's on a partition that's deleted or erased is \
             lost. Back up your files first: if the power goes off meanwhile, more can be lost.",
            "Hold to change the partitions and install",
        ),
        _ => (
            if disk.is_some_and(|d| d.windows) {
                "Windows and everything else on this disk will be erased. There's no way back."
            } else {
                "Everything on this disk will be erased. There's no way back."
            },
            "Hold to erase the disk and install",
        ),
    };
    (erased.into(), hold.into())
}

/// The chosen way, in the summary.
pub fn chosen_words(disk: Option<&Disk>, how: &How, spent: u64) -> String {
    match how {
        How::Recover(action) => action.words().0,
        How::Beside(way) => {
            let (title, about) = beside_words(disk, way, spent);
            format!("{title}. {about}")
        }
        How::Manual(layout) => {
            let mut words = "Partitioned by hand:".to_owned();
            for change in layout.describe() {
                words.push_str(&format!("\n• {change}"));
            }
            add_home_requirements(&mut words, layout);
            words
        }
        How::Erase => "Erase the whole disk".into(),
    }
}

/// What the progress page says at each `Step`.
pub fn step_words(how: &How) -> [String; 5] {
    if let How::Recover(action) = how {
        return [
            "Checking the disk and recovery options".into(),
            action.words().0,
            action.words().0,
            action.words().0,
            "Finishing recovery".into(),
        ];
    }
    let making_room = match (smaller(Some(how)), how) {
        (Some(name), _) => format!("Making {name} smaller"),
        (_, How::Manual(_)) => "Changing the partitions".into(),
        _ => "Making room for Adamite".into(),
    };
    let copying = match how {
        How::Erase => "Erasing the disk and copying Adamite",
        How::Beside(_) | How::Manual(_) => "Copying Adamite",
        How::Recover(_) => unreachable!(),
    };
    [
        "Checking the installation source and disk".into(),
        making_room,
        copying.into(),
        "Setting up your user".into(),
        "Finishing".into(),
    ]
}

/// These numbers describe the download alone. Other installation steps have no known total.
pub fn download_words(download: crate::progress::Download) -> Option<(f64, String)> {
    let (done, total) = (download.done, download.total);
    if total == 0 || done > total {
        return None;
    }
    let fraction = done as f64 / total as f64;
    let percent = (100 * u128::from(done)) / u128::from(total);
    let mut label = format!(
        "Downloading Adamite: {percent}% ({} of {})",
        size(done),
        size(total)
    );
    if let Some(speed) = download.bytes_per_second.filter(|s| *s > 0) {
        let seconds = (total - done).div_ceil(speed);
        label.push_str(&format!(" · {:.1} MB/s", speed as f64 / 1e6));
        if seconds >= 60 {
            label.push_str(&format!(" · about {} min left", seconds.div_ceil(60)));
        } else if seconds > 0 {
            label.push_str(&format!(" · about {seconds} s left"));
        }
    }
    Some((fraction, label))
}

/// A class for the list, and the same color for the bar.
pub fn color(layout: &Layout, item: &Piece) -> (&'static str, (f64, f64, f64, f64)) {
    let Piece::Slot(i) = item else {
        return ("free", (1.0, 1.0, 1.0, 0.08));
    };
    let slot = &layout.slots[*i];
    if layout.is_root(slot) {
        return ("adamite", (0.25, 0.88, 0.82, 1.0));
    }
    if layout.is_esp(slot) {
        return ("efi", (0.9, 0.65, 0.2, 1.0));
    }
    match layout.fstype(slot).as_str() {
        "ntfs" | "NTFS" => ("ntfs", (0.33, 0.52, 0.86, 1.0)),
        "btrfs" | "ext4" | "xfs" => ("linux", (0.5, 0.72, 0.38, 1.0)),
        _ => ("other", (0.55, 0.55, 0.6, 1.0)),
    }
}

/// A partition or free space, in the list of them.
pub fn part_words(layout: &Layout, item: &Piece) -> (String, String) {
    match *item {
        Piece::Free { size: bytes, .. } => ("Free space".to_owned(), size(bytes)),
        Piece::Slot(i) => {
            let slot = &layout.slots[i];
            let part = layout.part(slot);
            let name = part
                .map(|p| {
                    if p.label.is_empty() {
                        &p.kind
                    } else {
                        &p.label
                    }
                })
                .filter(|n| !n.is_empty())
                .map_or(String::new(), |n| format!(": {n}"));
            let title = match slot.number {
                Some(n) => format!("Partition {n}{name}"),
                None => "New partition".into(),
            };
            let fstype = layout.fstype(slot);
            let mut about = vec![
                if fstype.is_empty() {
                    "No filesystem".into()
                } else {
                    fstype
                },
                size(slot.size),
            ];
            if let Some(was) = part.map(|p| p.size).filter(|was| *was != slot.size) {
                about.push(format!("was {}", size(was)));
            }
            if layout.is_root(slot) {
                about.push("Adamite goes here".into());
            } else if layout.is_esp(slot) {
                about.push("EFI".into());
            } else if layout.is_home(slot) {
                about.push("Reused for /home · Resize unavailable".into());
            }
            if slot.number.is_some() && slot.format.is_some() {
                about.push("Will be erased".into());
            }
            (title, about.join(" · "))
        }
    }
}

/// How strong a network is, as the icon theme calls it.
pub fn signal(wifi: &Wifi) -> &'static str {
    match wifi.signal {
        75.. => "excellent",
        50..75 => "good",
        25..50 => "ok",
        _ => "weak",
    }
}

pub fn wifi_words(wifi: &Wifi, connected: bool) -> String {
    let mut about = vec![match signal(wifi) {
        "excellent" => "Strong signal",
        "good" => "Good signal",
        "ok" => "Fair signal",
        _ => "Weak signal",
    }];
    about.push(if wifi.secured {
        "Needs a password"
    } else {
        "Open"
    });
    if connected {
        about.insert(0, "Connected");
    }
    about.join(" · ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_shows_measured_downloads() {
        let download = |done, total, bytes_per_second| {
            download_words(crate::progress::Download {
                done,
                total,
                bytes_per_second,
            })
        };
        assert_eq!(download(0, 0, None), None);
        assert_eq!(download(11, 10, None), None);
        let (fraction, words) = download(100_000_000, 400_000_000, Some(5_000_000)).unwrap();
        assert_eq!(fraction, 0.25);
        assert!(
            words.contains("25%") && words.contains("5.0 MB/s") && words.contains("1 min left")
        );
        assert!(!download(9999, 10000, Some(0)).unwrap().1.contains("100%"));
    }

    #[test]
    fn pages_in_order() {
        assert_eq!(Page::Welcome.step(-1), None);
        assert_eq!(Page::Welcome.step(1), Some(Page::Network));
        assert_eq!(Page::Network.step(1), Some(Page::Keyboard));
        assert_eq!(Page::Disk.step(1), Some(Page::Space));
        assert_eq!(Page::Space.step(1), Some(Page::User));
        assert_eq!(Page::User.step(1), Some(Page::Confirm));
        assert_eq!(Page::Confirm.step(1), None);
        for page in [Page::Installing, Page::Done, Page::Failed] {
            assert_eq!(
                (page.step(-1), page.step(0), page.step(1)),
                (None, None, None)
            );
        }
    }

    #[test]
    fn says_whats_on_a_disk() {
        let part = |fstype: &str| crate::disk::Part {
            number: 1,
            start: 0,
            size: 0,
            fstype: fstype.into(),
            kind: String::new(),
            label: String::new(),
        };
        let disk = |windows: bool, fstypes: &[&str]| Disk {
            seq: 1,
            size: 0,
            model: String::new(),
            serial: String::new(),
            kind: Kind::Internal,
            partitions: fstypes.len(),
            windows,
            parts: fstypes.iter().map(|f| part(f)).collect(),
        };
        assert_eq!(contents(&disk(false, &[])), "Empty");
        assert_eq!(
            contents(&disk(false, &["vfat", "swap"])),
            "Has 2 partitions on it"
        );
        assert_eq!(
            contents(&disk(true, &["vfat", "ntfs"])),
            "Has Windows on it"
        );
        assert_eq!(
            contents(&disk(false, &["vfat", "btrfs"])),
            "Has Linux on it"
        );
        assert_eq!(
            contents(&disk(true, &["ntfs", "ext4", "crypto_LUKS"])),
            "Has Windows, Linux and an encrypted partition on it"
        );
    }

    #[test]
    fn sizes_as_in_shops() {
        assert_eq!(size(512_110_190_592), "512 GB");
        assert_eq!(size(1_000_204_886_016), "1.0 TB");
        assert_eq!(size(2_000_398_934_016), "2.0 TB");
    }
}
