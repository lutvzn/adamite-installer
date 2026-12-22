//! Erases the disk and installs Adamite on it. Runs as root, on the ISO.

use crate::{
    beside::{self, Beside, MIB},
    disk::{Disk, Part},
    editor::{Layout, Op},
    firmware, interrupted, luks, network, progress, recovery, source,
    user::User,
};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt, symlink},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
};

pub(crate) const DOWNLOAD: &str = "docker://ghcr.io/adamitelinux/adamite:latest";
const UPDATES: &str = "ghcr.io/adamitelinux/adamite:latest";
/// Packs the live system the ISO starts, which is Adamite's image, into PACKED. Comes with the image.
pub(crate) const PACK: &str = "/usr/libexec/adamite-live-image";
pub(crate) const PACKED: &str = "oci:/run/adamite-live-image:adamite";
const TARGET: &str = "/run/adamite-target";
pub const LOG: &str = "/run/adamite-installer.log";

pub struct Choices {
    pub disk: Disk,
    pub user: User,
    /// An X keyboard layout and its variant, such as "br" and "". The variant is often empty.
    pub layout: String,
    pub variant: String,
    /// Such as "America/Sao_Paulo".
    pub time_zone: String,
    /// The name of the device.
    pub hostname: String,
    /// The active NetworkManager profile UUID, only if the user chose to keep it.
    pub wifi: Option<String>,
    pub source: Source,
    pub how: How,
    /// Encrypts Adamite's partition, which this device's TPM unlocks, or else this key. None doesn't.
    pub recovery_key: Option<String>,
    /// The passphrase of the encrypted partition that gets smaller, if it's encrypted.
    pub unlock: Option<String>,
}

/// What happens to the disk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum How {
    Erase,
    /// Next to what's there, mostly Windows.
    Beside(Beside),
    /// Partitioned by hand.
    Manual(Layout),
    /// A local recovery action. Never enters the normal partitioning or user setup paths.
    Recover(recovery::Recovery),
}

/// Where the installed Adamite comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// The newest image, downloaded while installing.
    Download,
    /// The live system on the USB stick. Works offline, but is experimental.
    ThisStick,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Checking,
    /// Only next to Windows.
    MakingRoom,
    Copying,
    SettingUp,
    Finishing,
}

#[derive(Debug)]
pub struct Failure {
    pub reason: String,
    /// Whether the disk may have been erased already.
    pub disk_changed: bool,
}

pub fn install(choices: &Choices, on_step: impl FnMut(Step)) -> Result<(), Failure> {
    install_with_progress(choices, on_step, |_| {})
}

pub fn install_with_progress(
    choices: &Choices,
    mut on_step: impl FnMut(Step),
    mut on_download: impl FnMut(progress::Download),
) -> Result<(), Failure> {
    let mut reached = Step::Checking;
    let result = stay_awake().and_then(|_awake| {
        run(
            choices,
            &mut |step| {
                reached = step;
                on_step(step);
            },
            &mut on_download,
        )
    });
    result.map_err(|details| {
        eprintln!("{reached:?}: {details}");
        log(&format!("\nFailure stage: {reached:?}\nFAILED: {details}"));
        // So that trying again doesn't find the disk in use.
        if !matches!(choices.how, How::Recover(_)) {
            let _ = unmount();
        }
        Failure {
            reason: match reached {
                _ if matches!(choices.how, How::Recover(_)) => details,
                // The disk hasn't been changed yet.
                Step::Checking => details,
                // ntfsresize is safe to stop, but the partition table may already have changed.
                Step::MakingRoom => match &choices.how {
                    How::Beside(way @ Beside { shrink: Some(_), .. }) => {
                        let name = way.next_to.as_deref().unwrap_or("Windows");
                        format!(
                            "{name} couldn't be made smaller. It should still start, but check that it \
                             does before trying again. ({details})"
                        )
                    }
                    How::Manual(_) => format!("The partitions couldn't be changed. ({details})"),
                    _ => format!("Adamite's partition couldn't be made. ({details})"),
                },
                Step::Copying => match choices.source {
                    Source::Download => "Installing the downloaded image failed. Check the disk and the internet connection."
                        .into(),
                    Source::ThisStick => "Copying Adamite from this USB stick didn't work. This way is \
                                          experimental and needs about 4 GB of free memory. Try downloading \
                                          instead."
                        .into(),
                },
                Step::SettingUp => {
                    "Adamite was copied, but setting up the installed system failed.".into()
                }
                Step::Finishing => {
                    "Adamite was copied, but the disk couldn't be closed properly.".into()
                }
            },
            disk_changed: reached != Step::Checking,
        }
    })
}

fn run(
    choices: &Choices,
    on_step: &mut impl FnMut(Step),
    on_download: &mut impl FnMut(progress::Download),
) -> Result<(), String> {
    on_step(Step::Checking);
    File::create(LOG).map_err(|e| format!("{LOG}: {e}"))?;
    if let How::Recover(action) = &choices.how {
        return recovery::run(&choices.disk, action, on_step);
    }
    log(&format!("Installation source: {:?}", choices.source));
    choices.user.check()?;
    check_hostname(&choices.hostname)?;
    check_layout(&choices.layout, &choices.variant)?;
    check_time_zone(&choices.time_zone)?;
    firmware::check_install()?;
    unmount()?;
    // bootc reads this from the system it runs on, even when it installs another one. The ISO has none,
    // so Fedora's installer writes one too. This is what Adamite's image has.
    write(
        Path::new("/etc/ostree/prepare-root.conf"),
        "[composefs]\nenabled = yes\n[sysroot]\nreadonly = true\n",
    )?;
    if choices.source == Source::Download
        && command("nm-online", &["--quiet", "--timeout=10"], None).is_err()
    {
        return Err(
            "This device isn't connected to the internet. Connect it on the Internet page and try again.".into(),
        );
    }
    // Packing the live system can take minutes. Check the disk again *after* that,
    // before making room, formatting or handing it to bootc.
    let prepared = source::prepare(choices.source, on_download)?;
    let source = prepared.reference.as_str();
    let wifi = choices.wifi.as_deref().map(network::profile).transpose()?;
    if !choices.disk.is_unchanged()? {
        return Err(
            "The disk isn't there any more, or something on it changed. Choose it again.".into(),
        );
    }

    let fstype = |number: u32| {
        let part = choices.disk.parts.iter().find(|p| p.number == number);
        part.map_or("", |p| p.fstype.as_str())
    };
    let shrinks: Vec<(u32, u64)> = match &choices.how {
        How::Beside(way) => way
            .shrink
            .filter(|s| fstype(s.0) == "ntfs")
            .into_iter()
            .collect(),
        How::Manual(layout) => layout
            .ops()
            .into_iter()
            .filter_map(|op| match op {
                Op::Resize {
                    number,
                    size,
                    fstype: Some(fs),
                    ..
                } if fs == "ntfs" => Some((number, size)),
                _ => None,
            })
            .collect(),
        How::Erase => Vec::new(),
        How::Recover(_) => unreachable!(),
    };
    // Adamite's boot files go in the EFI partition's fedora folder, so another Fedora's there would be
    // lost. Next to it, Adamite gets an EFI partition of its own.
    let own_esp = match &choices.how {
        How::Beside(way) => has_fedora(&choices.disk.partition(way.esp))?,
        How::Manual(layout) => {
            if !layout.is_for(&choices.disk) {
                return Err("The partition plan belongs to a different disk.".into());
            }
            layout.check()?;
            if let Some(number) = layout.kept_esp()
                && has_fedora(&choices.disk.partition(number))?
            {
                return Err("The EFI partition you chose has a folder named fedora already, from Fedora or \
                            a system based on it, such as Bazzite. Adamite's boot files would replace it, \
                            and that system wouldn't start any more. Make a new EFI partition for Adamite."
                    .into());
            }
            false
        }
        How::Erase => false,
        How::Recover(_) => unreachable!(),
    };
    if let How::Beside(Beside {
        shrink: Some((number, _)),
        ..
    }) = &choices.how
        && fstype(*number) == "crypto_LUKS"
    {
        // Before anything is written, as is the passphrase.
        let pass = choices.unlock.as_deref().unwrap_or_default();
        luks::open(&choices.disk.partition(*number), pass, false)?;
        luks::close();
    }
    for (number, size) in shrinks {
        // Before anything is written, so that a Windows that didn't shut down fully changes nothing.
        let part = choices.disk.partition(number);
        let size = size.to_string();
        let said = output(
            "ntfsresize",
            &["--no-progress-bar", "--no-action", "--size", &size, &part],
        )?;
        if !said.0 {
            return Err(beside::why_not(&said.1));
        }
    }
    fs::create_dir_all(TARGET).map_err(|e| format!("{TARGET}: {e}"))?;
    let home = if let How::Manual(layout) = &choices.how
        && let Some(part) = layout.home_partition()
    {
        if choices.recovery_key.is_some() {
            return Err("Turn off encryption to reuse this separate /home partition.".into());
        }
        Some(Home::check(&choices.disk, part, &choices.user)?)
    } else {
        None
    };
    // Recheck after image preparation and other potentially slow probes.
    firmware::check_install()?;
    if home.is_some() && !choices.disk.is_unchanged()? {
        return Err("The disk changed while checking /home. Choose it again.".into());
    }
    match &choices.how {
        How::Erase if choices.recovery_key.is_none() => {
            on_step(Step::Copying);
            command("bootc", &bootc_args(&choices.disk.path(), source), None)?;
            on_step(Step::SettingUp);
            // bootc makes a BIOS boot partition, an EFI one and the system's, in this order.
            command("mount", &[&choices.disk.partition(3), TARGET], None)?;
        }
        _ => {
            on_step(Step::MakingRoom);
            let (part, esp) = match &choices.how {
                How::Beside(way) => {
                    make_room(&choices.disk, way, own_esp, choices.unlock.as_deref())?
                }
                How::Manual(layout) => apply(&choices.disk, layout)?,
                How::Erase => erase(&choices.disk)?,
                How::Recover(_) => unreachable!(),
            };
            on_step(Step::Copying);
            // The other systems are on the EFI partition Adamite uses, or the one it didn't, with Fedora.
            let others = if own_esp {
                let How::Beside(way) = &choices.how else {
                    unreachable!()
                };
                let shared = choices.disk.partition(way.esp);
                let dir = "/run/adamite-look-efi";
                command("mount", &["-o", "ro", &shared, dir], None)?;
                let fedora = way.next_to.as_deref().unwrap_or("Fedora");
                let found = other_systems(Path::new(dir), &fs_uuid(&shared)?, Some(fedora));
                command("umount", &[dir], None)?;
                found
            } else {
                String::new()
            };
            let luks = match &choices.recovery_key {
                Some(key) => {
                    let (boot, part) = split_boot(&choices.disk, &part)?;
                    let uuid = encrypt(&part, key)?;
                    let root = format!("/dev/mapper/{OPENED}");
                    command(
                        "mkfs.btrfs",
                        &["--force", "--label", "adamite", &root],
                        None,
                    )?;
                    command("mkfs.ext4", &["-F", "-L", "boot", &boot], None)?;
                    command("mount", &[&root, TARGET], None)?;
                    let dir = format!("{TARGET}/boot");
                    fs::create_dir_all(&dir).map_err(|e| format!("{dir}: {e}"))?;
                    command("mount", &[&boot, &dir], None)?;
                    Some(uuid)
                }
                None => {
                    command("mount", &[&part, TARGET], None)?;
                    None
                }
            };
            let efi = format!("{TARGET}/boot/efi");
            fs::create_dir_all(&efi).map_err(|e| format!("{efi}: {e}"))?;
            command("mount", &[&esp, &efi], None)?;
            let others = if own_esp {
                others
            } else {
                other_systems(Path::new(&efi), &fs_uuid(&esp)?, None)
            };
            let args = beside_args(source, luks.as_deref());
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            if own_esp {
                let How::Beside(way) = &choices.how else {
                    unreachable!()
                };
                // bootupd installs to the first EFI partition on the disk, which is the other Fedora's, so
                // that one isn't one while it does.
                // Record the pair on Adamite's EFI partition before touching the original one.
                // bootupd points the firmware's "Fedora" entry at Adamite, and that was the other one's, so
                // it gets one with its own name. Made first, so that bootupd's goes before it.
                let name = way.next_to.as_deref().unwrap_or("Fedora (before Adamite)");
                command(
                    "efibootmgr",
                    &[
                        "--quiet",
                        "--create",
                        "--disk",
                        &choices.disk.path(),
                        "--part",
                        &way.esp.to_string(),
                        "--label",
                        name,
                        "--loader",
                        "\\EFI\\fedora\\shimx64.efi",
                    ],
                    None,
                )?;
                interrupted::record(&choices.disk, way.esp, &esp, Path::new(&efi))?;
                // Even a failed notification from partx or udev can mean sfdisk succeeded.
                let installed = set_type(&choices.disk, way.esp, LINUX)
                    .and_then(|()| command("bootc", &args, None));
                set_type(&choices.disk, way.esp, EFI)?;
                interrupted::clear(Path::new(&efi))?;
                installed?;
            } else {
                command("bootc", &args, None)?;
            }
            on_step(Step::SettingUp);
            if !others.is_empty() {
                write(
                    Path::new(&format!("{TARGET}/boot/grub2/custom.cfg")),
                    &others,
                )?;
            }
        }
    }
    let root = deployment(Path::new(TARGET))?;
    // /var is shared between all versions of the system, so it isn't part of this one.
    let var = format!("{TARGET}/ostree/deploy/default/var");
    command("mount", &["--bind", &var, text(&root.join("var"))?], None)?;
    if let Some(home) = &home {
        home.mount(&root, &choices.user)?;
    }
    if let Some(profile) = wifi {
        // configure relabels /etc with the installed system's SELinux policy.
        profile.install(&root)?;
    }
    configure(&root, choices, home.is_some())?;

    on_step(Step::Finishing);
    unmount()
}

/// Keeps the PC from sleeping or turning off, also when the lid closes or someone presses the power button,
/// until this is dropped.
struct Awake(Child);

fn stay_awake() -> Result<Awake, String> {
    // `cat` ends when its input closes, so also if the installer crashes.
    Command::new("systemd-inhibit")
        .args([
            "--what=sleep:idle:shutdown:handle-lid-switch:handle-power-key",
            "--who=Adamite",
        ])
        .args(["--why=Installing", "--mode=block", "cat"])
        .stdin(Stdio::piped())
        .spawn()
        .map(Awake)
        .map_err(|e| format!("systemd-inhibit: {e}"))
}

impl Drop for Awake {
    fn drop(&mut self) {
        drop(self.0.stdin.take());
        let _ = self.0.wait();
    }
}

/// Shrinks the other system if it has to, and makes Adamite's partition, and its own EFI partition at the
/// start of the room if `own_esp`. Returns both.
fn make_room(
    disk: &Disk,
    way: &Beside,
    own_esp: bool,
    unlock: Option<&str>,
) -> Result<(String, String), String> {
    // In the log, so the old partition table can be put back by hand.
    command("sfdisk", &["--dump", &disk.path()], None)?;
    if let Some((number, size)) = way.shrink {
        let fstype = disk
            .parts
            .iter()
            .find(|p| p.number == number)
            .map(|p| p.fstype.as_str());
        if fstype == Some("crypto_LUKS") {
            // The filesystem inside gets smaller, then the partition. The encryption's header stays.
            let part = disk.partition(number);
            let opened = luks::open(&part, unlock.unwrap_or_default(), true)?;
            let shrunk = luks::look_open(&part, &opened)
                .and_then(|(fstype, header)| shrink_fs(&opened, &fstype, size - header));
            luks::close();
            shrunk?;
            resize(disk, number, size, None, false)?;
        } else {
            resize(disk, number, size, Some(fstype.unwrap_or("ntfs")), false)?;
        }
    }
    let esp_size = if own_esp { OWN_ESP } else { 0 };
    let start = way.start + esp_size;
    let mut lines = String::new();
    if own_esp {
        lines.push_str(&format!(
            "start={}MiB, size={}MiB, type={EFI}\n",
            way.start / MIB,
            esp_size / MIB
        ));
    }
    lines.push_str(&format!(
        "start={}MiB, size={}MiB, type={LINUX}\n",
        start / MIB,
        (way.size - esp_size) / MIB
    ));
    command("sfdisk", &["--append", &disk.path()], Some(&lines))?;
    command("udevadm", &["settle"], None)?;
    let now = disk.refreshed().ok_or("The disk isn't there any more.")?;
    let made = |at: u64| {
        now.parts
            .iter()
            .find(|p| p.start == at)
            .map(|p| disk.partition(p.number))
            .ok_or("Adamite's new partition isn't there.")
    };
    let part = made(start)?;
    command(
        "mkfs.btrfs",
        &["--force", "--label", "adamite", &part],
        None,
    )?;
    let esp = if own_esp {
        let esp = made(way.start)?;
        command("mkfs.vfat", &["-F", "32", "-n", "ADAMITE", &esp], None)?;
        esp
    } else {
        disk.partition(way.esp)
    };
    Ok((part, esp))
}

/// Adamite's own EFI partition, next to a Fedora that has the fedora folder on the other one.
pub const OWN_ESP: u64 = 512 * MIB;

use crate::editor::{EFI, LINUX};

/// Whether an EFI partition has a fedora folder, which is where Adamite's boot files go too.
pub fn has_fedora(partition: &str) -> Result<bool, String> {
    let dir = "/run/adamite-look-efi";
    fs::create_dir_all(dir).map_err(|e| format!("{dir}: {e}"))?;
    command("mount", &["-o", "ro", partition, dir], None)?;
    let taken = Path::new(dir).join("EFI/fedora").exists();
    command("umount", &[dir], None)?;
    Ok(taken)
}

fn fs_uuid(partition: &str) -> Result<String, String> {
    let (ok, said) = output("blkid", &["-s", "UUID", "-o", "value", partition])?;
    let uuid = said.trim();
    if !ok || uuid.is_empty() {
        return Err(format!("{partition} has no filesystem ID."));
    }
    Ok(uuid.to_owned())
}

pub(crate) fn set_type(disk: &Disk, number: u32, kind: &str) -> Result<(), String> {
    let path = disk.path();
    command(
        "sfdisk",
        &[
            "--no-reread",
            "--part-type",
            &path,
            &number.to_string(),
            kind,
        ],
        None,
    )?;
    command("partx", &["--update", &path], None)?;
    // So that lsblk, which bootupd asks, has the new type.
    command(
        "udevadm",
        &["trigger", "--action=change", "--settle", &path],
        None,
    )
}

/// Tells the kernel about a changed partition table.
fn reread(disk: &Disk) -> Result<(), String> {
    command("partx", &["--update", &disk.path()], None)?;
    command("udevadm", &["settle"], None)
}

/// Makes a partition smaller or larger, and its filesystem with it unless `fstype` is None. It keeps
/// its start.
fn resize(
    disk: &Disk,
    number: u32,
    size: u64,
    fstype: Option<&str>,
    grow: bool,
) -> Result<(), String> {
    let part = disk.partition(number);
    let line = format!(", {}MiB\n", size / MIB);
    let table = || {
        command(
            "sfdisk",
            &["--no-reread", "-N", &number.to_string(), &disk.path()],
            Some(&line),
        )?;
        reread(disk)
    };
    match (fstype, grow) {
        (None | Some(""), _) => table(),
        (Some(fstype), false) => {
            shrink_fs(&part, fstype, size)?;
            table()
        }
        (Some("ntfs"), true) => {
            table()?;
            command("ntfsresize", &["--no-progress-bar", &part], Some("y\n"))
        }
        (Some("ext4"), true) => {
            table()?;
            command("e2fsck", &["-f", "-y", &part], None)?;
            command("resize2fs", &[&part], None)
        }
        (Some("btrfs"), true) => {
            table()?;
            btrfs_resize(&part, "max")
        }
        (Some(other), true) => Err(format!("{other} partitions can't be resized.")),
    }
}

/// Makes the filesystem on a partition, or in an opened encrypted one, `size` bytes small.
fn shrink_fs(device: &str, fstype: &str, size: u64) -> Result<(), String> {
    match fstype {
        "ntfs" => command(
            "ntfsresize",
            &["--no-progress-bar", "--size", &size.to_string(), device],
            Some("y\n"),
        ),
        "ext4" => {
            command("e2fsck", &["-f", "-y", device], None)?;
            command("resize2fs", &[device, &format!("{}K", size / 1024)], None)
        }
        "btrfs" => btrfs_resize(device, &size.to_string()),
        other => Err(format!("{other} partitions can't be resized.")),
    }
}

fn btrfs_resize(device: &str, to: &str) -> Result<(), String> {
    let dir = "/run/adamite-resize";
    fs::create_dir_all(dir).map_err(|e| format!("{dir}: {e}"))?;
    command("mount", &[device, dir], None)?;
    let done = command("btrfs", &["filesystem", "resize", to, dir], None);
    command("umount", &[dir], None)?;
    done
}

/// A menu entry for each other system on the EFI partition with this filesystem ID, for GRUB's menu,
/// which then shows for 5 seconds instead of staying hidden. Empty if there's none. The fedora folder is
/// Adamite's own, unless it's on another EFI partition: then it's the system named `fedora`.
fn other_systems(efi: &Path, uuid: &str, fedora: Option<&str>) -> String {
    let mut found: Vec<(String, String)> = Vec::new();
    for dir in fs::read_dir(efi.join("EFI"))
        .into_iter()
        .flatten()
        .flatten()
    {
        let name = dir.file_name().to_string_lossy().into_owned();
        if name.is_empty()
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        {
            continue;
        }
        // Most start with shim and GRUB, openSUSE's without the x64. Then systemd-boot, rEFInd and Limine.
        const LINUX: &[&str] = &[
            "shimx64.efi",
            "shim.efi",
            "grubx64.efi",
            "grub.efi",
            "systemd-bootx64.efi",
            "refind_x64.efi",
            "BOOTX64.EFI",
        ];
        let (title, loaders): (String, &[&str]) = match name.to_lowercase().as_str() {
            "fedora" => match fedora {
                Some(title) => (title.into(), LINUX),
                None => continue,
            },
            "boot" => continue,
            "microsoft" => ("Windows".into(), &["Boot/bootmgfw.efi"]),
            "opensuse" => ("openSUSE".into(), LINUX),
            // Arch, NixOS or Pop!_OS, which can't be told apart here.
            "systemd" => ("Linux".into(), LINUX),
            _ => {
                let mut title = name.clone();
                title[..1].make_ascii_uppercase();
                (title, LINUX)
            }
        };
        if let Some(loader) = loaders.iter().find(|l| dir.path().join(l).is_file()) {
            found.push((title, format!("/EFI/{name}/{loader}")));
        }
    }
    found.sort();
    let mut menu = String::new();
    for (title, loader) in &found {
        menu.push_str(&format!(
            "menuentry '{title}' {{\n  insmod part_gpt\n  insmod fat\n  insmod chain\n  \
             search --no-floppy --fs-uuid --set=root {uuid}\n  chainloader {loader}\n}}\n"
        ));
    }
    if menu.is_empty() {
        menu
    } else {
        format!("set timeout_style=menu\nset timeout=5\n{menu}")
    }
}

/// Changes the partitions as planned, and returns Adamite's partition and the EFI partition.
fn apply(disk: &Disk, layout: &Layout) -> Result<(String, String), String> {
    let path = disk.path();
    // In the log, so the old partition table can be put back by hand.
    command("sfdisk", &["--dump", &path], None)?;
    // The partition is found by where it starts, because new ones get numbers only when they're made.
    let mut found: Vec<(u64, String)> = Vec::new();
    let mut creates = String::new();
    for op in layout.ops() {
        match op {
            Op::NewTable => command("wipefs", &["--all", &path], None)?,
            Op::Delete(number) => {
                command(
                    "sfdisk",
                    &["--no-reread", "--delete", &path, &number.to_string()],
                    None,
                )?;
                reread(disk)?;
            }
            Op::Resize {
                number,
                size,
                fstype,
                grow,
            } => resize(disk, number, size, fstype.as_deref(), grow)?,
            Op::SetType { number, kind } => {
                command(
                    "sfdisk",
                    &[
                        "--no-reread",
                        "--part-type",
                        &path,
                        &number.to_string(),
                        kind,
                    ],
                    None,
                )?;
                reread(disk)?;
            }
            Op::Create { start, size, kind } => creates.push_str(&format!(
                "start={}MiB, size={}MiB, type={kind}\n",
                start / MIB,
                size / MIB
            )),
            Op::Format { start, fs, root } => {
                if !creates.is_empty() {
                    let mut args = vec!["--no-reread", "--append"];
                    if layout.new_table {
                        creates.insert_str(0, "label: gpt\n");
                        args = vec!["--no-reread", "--wipe", "always"];
                    }
                    args.push(&path);
                    command("sfdisk", &args, Some(&creates))?;
                    creates.clear();
                    reread(disk)?;
                }
                if found.is_empty() {
                    let now = disk.refreshed().ok_or("The disk isn't there any more.")?;
                    found = now
                        .parts
                        .iter()
                        .map(|p| (p.start, disk.partition(p.number)))
                        .collect();
                }
                let part = &found
                    .iter()
                    .find(|(at, _)| *at == start)
                    .ok_or("A new partition isn't there.")?
                    .1;
                command("wipefs", &["--all", part], None)?;
                let (program, options) = fs.mkfs();
                let mut args = options.to_vec();
                if root {
                    args.extend(["--label", "adamite"]);
                }
                args.push(part);
                command(program, &args, None)?;
            }
        }
    }
    let part_at = |start: Option<u64>| -> Result<String, String> {
        let start = start.ok_or("Adamite's or the EFI partition wasn't chosen.")?;
        if let Some((_, part)) = found.iter().find(|(at, _)| *at == start) {
            return Ok(part.clone());
        }
        let now = disk.refreshed().ok_or("The disk isn't there any more.")?;
        now.parts
            .iter()
            .find(|p| p.start == start)
            .map(|p| disk.partition(p.number))
            .ok_or_else(|| "A partition isn't where it should be.".into())
    };
    Ok((part_at(layout.root)?, part_at(layout.esp)?))
}

fn beside_args(source: &str, luks: Option<&str>) -> Vec<String> {
    let mut args: Vec<String> = [
        "install",
        "to-filesystem",
        "--skip-finalize",
        "--source-imgref",
        source,
        "--target-imgref",
        UPDATES,
        "--skip-fetch-check",
    ]
    .map(Into::into)
    .into();
    if let Some(uuid) = luks {
        // The system unlocks Adamite's partition with the TPM at boot, or else asks for the recovery key.
        args.extend([
            "--karg".into(),
            format!("rd.luks.uuid={uuid}"),
            "--karg".into(),
            "rd.luks.options=tpm2-device=auto".into(),
        ]);
    }
    args.push(TARGET.into());
    args
}

/// A new partition table with an EFI partition and Adamite's, for an encrypted Adamite. Without encryption,
/// bootc makes them.
fn erase(disk: &Disk) -> Result<(String, String), String> {
    let path = disk.path();
    let table = format!(
        "label: gpt\nsize={}MiB, type={EFI}\ntype={LINUX}\n",
        OWN_ESP / MIB
    );
    command(
        "sfdisk",
        &["--wipe", "always", "--wipe-partitions", "always", &path],
        Some(&table),
    )?;
    command("udevadm", &["settle"], None)?;
    let esp = disk.partition(1);
    command("mkfs.vfat", &["-F", "32", "-n", "EFI", &esp], None)?;
    Ok((disk.partition(2), esp))
}

/// Splits Adamite's new partition in two: a /boot that GRUB can read, and the rest, to encrypt.
fn split_boot(disk: &Disk, part: &str) -> Result<(String, String), String> {
    let gone = "The disk isn't there any more.";
    let now = disk.refreshed().ok_or(gone)?;
    let old = now
        .parts
        .iter()
        .find(|p| disk.partition(p.number) == part)
        .ok_or("Adamite's new partition isn't there.")?;
    let (start, end) = (old.start.div_ceil(MIB), (old.start + old.size) / MIB);
    let boot = BOOT_SIZE / MIB;
    command(
        "sfdisk",
        &["--delete", &disk.path(), &old.number.to_string()],
        None,
    )?;
    let lines = format!(
        "start={start}MiB, size={boot}MiB, type={LINUX}\nstart={}MiB, size={}MiB, type={LINUX}\n",
        start + boot,
        end - start - boot
    );
    command("sfdisk", &["--append", &disk.path()], Some(&lines))?;
    command("udevadm", &["settle"], None)?;
    let now = disk.refreshed().ok_or(gone)?;
    let at = |mib: u64| {
        now.parts
            .iter()
            .find(|p| p.start == mib * MIB)
            .map(|p| disk.partition(p.number))
            .ok_or("Adamite's new partitions aren't there.")
    };
    Ok((at(start)?, at(start + boot)?))
}

/// Encrypts Adamite's partition with the recovery key, lets this device's TPM unlock it too, and opens it
/// as OPENED. Returns its UUID, by which the system finds it at boot.
fn encrypt(part: &str, key: &str) -> Result<String, String> {
    let file = "/run/adamite-recovery-key";
    let _ = fs::remove_file(file);
    // Only root can read it, and only while it's needed. Without a newline, which isn't typed at boot.
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(file)
        .and_then(|mut f| f.write_all(key.as_bytes()))
        .map_err(|e| format!("{file}: {e}"))?;
    let unlock = format!("--unlock-key-file={file}");
    let done = command(
        "cryptsetup",
        &[
            "luksFormat",
            "--batch-mode",
            "--type",
            "luks2",
            "--key-file",
            file,
            part,
        ],
        None,
    )
    // PCR 7 holds the Secure Boot state, so the TPM refuses when that changes, or for another system.
    .and_then(|()| {
        command(
            "systemd-cryptenroll",
            &["--tpm2-device=auto", "--tpm2-pcrs=7", &unlock, part],
            None,
        )
    })
    .and_then(|()| {
        command(
            "cryptsetup",
            &["open", "--key-file", file, part, OPENED],
            None,
        )
    });
    let _ = fs::remove_file(file);
    done?;
    fs_uuid(part)
}

/// A key in systemd's format for recovery keys: 64 letters that are hard to mix up, in groups of eight.
pub fn recovery_key() -> String {
    const MODHEX: &[u8; 16] = b"cbdefghijklnrtuv";
    let mut bytes = [0u8; 32];
    File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut bytes))
        .expect("/dev/urandom can be read");
    let letters: Vec<char> = bytes
        .iter()
        .flat_map(|b| [MODHEX[usize::from(b >> 4)], MODHEX[usize::from(b & 15)]])
        .map(char::from)
        .collect();
    letters
        .chunks(8)
        .map(|group| group.iter().collect::<String>())
        .collect::<Vec<_>>()
        .join("-")
}

/// Adamite's encrypted partition while it's open, and the /boot next to it.
const OPENED: &str = "adamite-root";
pub const BOOT_SIZE: u64 = 1024 * MIB;

/// Whether installing from the USB stick, without the internet, is possible here.
pub fn can_install_offline() -> bool {
    source::can_pack() || Path::new(source::ISO_IMAGE).join("oci-layout").is_file()
}

fn bootc_args<'a>(disk: &'a str, source: &'a str) -> [&'a str; 11] {
    [
        "install",
        "to-disk",
        "--wipe",
        "--filesystem",
        "btrfs",
        "--source-imgref",
        source,
        "--target-imgref",
        UPDATES,
        "--skip-fetch-check",
        disk,
    ]
}

/// The folder with the system that was just installed. There is only one.
fn deployment(target: &Path) -> Result<PathBuf, String> {
    let folder = target.join("ostree/deploy/default/deploy");
    let mut found = fs::read_dir(&folder)
        .map_err(|e| format!("{}: {e}", folder.display()))?
        .filter_map(|entry| Some(entry.ok()?.path()))
        .filter(|path| path.is_dir());
    match (found.next(), found.next()) {
        (Some(path), None) => Ok(path),
        _ => Err(format!("{}: expected one system", folder.display())),
    }
}

/// A separate home volume inspected before applying the partition plan. It stays unmounted while
/// bootc runs. Afterwards we mount it for account setup and save the mount in fstab.
struct Home {
    partition: String,
    uuid: String,
    filesystem: String,
    subvolume: Option<u64>,
}

impl Home {
    fn check(disk: &Disk, part: &Part, user: &User) -> Result<Self, String> {
        let mut home = Self {
            partition: disk.partition(part.number),
            uuid: String::new(),
            filesystem: part.fstype.clone(),
            subvolume: None,
        };
        home.uuid = home.identity()?;
        let options = match home.filesystem.as_str() {
            "ext4" => "ro,noload,nosuid,nodev,noexec",
            "btrfs" => "ro,rescue=nologreplay,nosuid,nodev,noexec",
            _ => return Err("Choose an existing ext4 or Btrfs partition for /home.".into()),
        };
        home.mount_at(TARGET, options)?;
        let checked = (|| {
            check_home(Path::new(TARGET), user)?;
            if home.filesystem == "btrfs" {
                let (ok, devices) = output("btrfs", &["filesystem", "show", "--raw", TARGET])?;
                if !ok
                    || !devices
                        .lines()
                        .any(|line| line.trim_start().starts_with("Total devices 1 "))
                {
                    return Err("A Btrfs /home must be on a single device.".into());
                }
                let (ok, id) = output("btrfs", &["inspect-internal", "rootid", TARGET])?;
                home.subvolume = id.trim().parse().ok().filter(|id| *id > 0 && ok);
                if home.subvolume.is_none() {
                    return Err("Couldn't identify the Btrfs home subvolume.".into());
                }
            }
            Ok(home)
        })();
        command("umount", &[TARGET], None)?;
        checked
    }

    fn identity(&self) -> Result<String, String> {
        let (ok, uuid) = output(
            "blkid",
            &[
                "-c",
                "/dev/null",
                "-s",
                "UUID",
                "-o",
                "value",
                &self.partition,
            ],
        )?;
        let uuid = uuid.trim();
        if !ok || !valid_home_uuid(uuid) {
            return Err("The /home partition doesn't have a usable filesystem UUID.".into());
        }
        let filter = format!("UUID={uuid}");
        let (ok, devices) = output("blkid", &["-c", "/dev/null", "-t", &filter, "-o", "device"])?;
        let mut devices = devices.lines().map(str::trim);
        let selected = fs::canonicalize(&self.partition).map_err(|e| format!("/home: {e}"))?;
        if !ok
            || devices
                .next()
                .and_then(|device| fs::canonicalize(device).ok())
                != Some(selected)
            || devices.next().is_some()
        {
            return Err(
                "More than one device has the /home filesystem UUID, or the partition moved."
                    .into(),
            );
        }
        Ok(uuid.into())
    }

    fn mount_at(&self, at: &str, options: &str) -> Result<(), String> {
        command(
            "mount",
            &["-t", &self.filesystem, "-o", options, &self.partition, at],
            None,
        )
        .map_err(|_| "Couldn't mount the selected /home partition.".into())
    }

    fn mount(&self, root: &Path, user: &User) -> Result<(), String> {
        if self.identity()? != self.uuid {
            return Err("The /home partition changed. Choose it again.".into());
        }
        let home = root.join("var/home");
        fs::create_dir_all(&home).map_err(|e| format!("/var/home: {e}"))?;
        if !fs::symlink_metadata(&home).is_ok_and(|metadata| metadata.is_dir()) {
            return Err("The new system's /var/home isn't a directory.".into());
        }
        let mut options = "rw,nosuid,nodev,noexec".to_owned();
        if let Some(id) = self.subvolume {
            options.push_str(&format!(",subvolid={id}"));
        }
        self.mount_at(text(&home)?, &options)?;
        check_home(&home, user)?;

        let fstab = root.join("etc/fstab");
        let contents = match fs::read_to_string(&fstab) {
            Ok(content) => content,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(err) => return Err(format!("/etc/fstab: {err}")),
        };
        let options = self
            .subvolume
            .map_or_else(|| "defaults".into(), |id| format!("subvolid={id}"));
        let pass = if self.filesystem == "ext4" { 2 } else { 0 };
        let line = format!(
            "UUID={} /var/home {} {options} 0 {pass}\n",
            self.uuid, self.filesystem
        );
        let contents = home_fstab(contents, &line)?;
        write(&fstab, &contents)
    }
}

fn valid_home_uuid(uuid: &str) -> bool {
    uuid.len() == 36
        && uuid.bytes().enumerate().all(|(i, byte)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                byte == b'-'
            } else {
                byte.is_ascii_hexdigit()
            }
        })
}

fn check_home(root: &Path, user: &User) -> Result<(), String> {
    let owner = fs::symlink_metadata(root.join(&user.name))
        .ok()
        .filter(|metadata| metadata.is_dir())
        .map(|metadata| (metadata.uid(), metadata.gid()));
    match owner {
        Some(owner) if owner == (user.uid, user.gid) => Ok(()),
        Some((uid, gid)) => Err(format!(
            "The existing home for {} uses user ID {uid} and group ID {gid}. \
             Enter the same IDs on the user page to keep its ownership.",
            user.name
        )),
        None => Err(format!(
            "This partition doesn't contain an existing home folder for {}. \
             Choose the correct partition and use the existing username.",
            user.name
        )),
    }
}

fn home_fstab(mut contents: String, line: &str) -> Result<String, String> {
    if contents
        .lines()
        .filter(|line| !line.trim_start().starts_with('#'))
        .any(|line| matches!(line.split_whitespace().nth(1), Some("/home" | "/var/home")))
    {
        return Err("The new system already has a /home mount in /etc/fstab.".into());
    }
    if !contents.is_empty() && !contents.ends_with('\n') {
        contents.push('\n');
    }
    contents.push_str(line);
    Ok(contents)
}

/// Everything bootc leaves out: the user, the keyboard, the time zone and the language.
fn configure(root: &Path, choices: &Choices, separate_home: bool) -> Result<(), String> {
    let chroot = |args: &[&str], input| command("chroot", &[&[text(root)?], args].concat(), input);
    let etc = root.join("etc");
    let keymaps = root.join("usr/lib/kbd/keymaps/xkb");
    write(
        &etc.join("vconsole.conf"),
        &vconsole(&choices.layout, &choices.variant, &keymaps),
    )?;
    write(&etc.join("locale.conf"), "LANG=en_US.UTF-8\n")?;
    write(&etc.join("hostname"), &format!("{}\n", choices.hostname))?;
    let zone = format!("usr/share/zoneinfo/{}", choices.time_zone);
    if !root.join(&zone).is_file() {
        return Err(format!(
            "Adamite doesn't have the time zone {}.",
            choices.time_zone
        ));
    }
    symlink(format!("../{zone}"), etc.join("localtime"))
        .map_err(|e| format!("/etc/localtime: {e}"))?;

    // Everything written here gets the wrong SELinux label, and the new system would refuse to read it.
    // The ISO's own setfiles doesn't know all labels of the image, so use the image's.
    let relabel = |paths: &[&str]| {
        let file_contexts = "/etc/selinux/targeted/contexts/files/file_contexts";
        chroot(&[&["setfiles", file_contexts], paths].concat(), None)
    };
    let user = &choices.user;
    fs::create_dir_all(root.join("var/home")).map_err(|e| format!("/var/home: {e}"))?;
    // Where SELinux is enforcing, useradd may only make the home in a folder labeled for homes.
    relabel(&["/var/home"])?;
    // useradd would make the group itself, but only with the same ID as the user.
    chroot(
        &["groupadd", "--gid", &user.gid.to_string(), "--", &user.name],
        None,
    )?;
    let home = format!("/var/home/{}", user.name);
    let uid = user.uid.to_string();
    let mut args = vec!["useradd", "--uid", &uid, "--gid", &user.name];
    if separate_home {
        args.extend(["--no-create-home", "--home-dir", &home]);
    } else {
        args.push("--create-home");
    }
    args.extend([
        "--groups",
        "wheel",
        "--comment",
        &user.full_name,
        "--",
        &user.name,
    ]);
    chroot(&args, None)?;
    // useradd left /etc/shadow labeled like /etc. Where SELinux is enforcing, as in the live system,
    // chpasswd may only replace it once it has its own label again.
    relabel(&["/etc"])?;
    let password = format!(
        "{}:{}
",
        user.name, user.password
    );
    chroot(&["chpasswd"], Some(&password))?;
    if separate_home {
        // The existing home was labeled before creating the account. Don't traverse it twice.
        chroot(
            &[
                "setfiles",
                "-e",
                "/var/home",
                "/etc/selinux/targeted/contexts/files/file_contexts",
                "/etc",
                "/var",
            ],
            None,
        )
    } else {
        relabel(&["/etc", "/var"])
    }
}

/// adamite-greeter and the desktops read XKBLAYOUT, and the text console KEYMAP. Not every layout has a
/// console version. Without one, the console stays US.
fn vconsole(layout: &str, variant: &str, keymaps: &Path) -> String {
    let keymap = if variant.is_empty() {
        layout.to_owned()
    } else {
        format!("{layout}-{variant}")
    };
    let mut file = String::new();
    if keymaps.join(format!("{keymap}.map.gz")).is_file() {
        file += &format!("KEYMAP={keymap}\n");
    }
    file += &format!("XKBLAYOUT={layout}\n");
    if !variant.is_empty() {
        file += &format!("XKBVARIANT={variant}\n");
    }
    file
}

pub fn check_hostname(name: &str) -> Result<(), &'static str> {
    let plain = name
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    if name.is_empty() || name.len() > 63 || !plain || name.starts_with('-') || name.ends_with('-')
    {
        return Err("The device name can only have small letters, digits, and - in between.");
    }
    Ok(())
}

fn check_layout(layout: &str, variant: &str) -> Result<(), String> {
    let plain = |s: &str| {
        s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
    };
    if layout.is_empty() || !plain(layout) || !plain(variant) {
        return Err("This keyboard layout doesn't exist.".into());
    }
    Ok(())
}

fn check_time_zone(zone: &str) -> Result<(), String> {
    let plain = |s: &str| {
        !s.is_empty()
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '+'))
    };
    if !zone.split('/').all(plain) || !Path::new("/usr/share/zoneinfo").join(zone).is_file() {
        return Err("This time zone doesn't exist.".into());
    }
    Ok(())
}

/// Also what bootc leaves mounted: the first when it's done, the second when it fails.
fn unmount() -> Result<(), String> {
    for place in [TARGET, "/run/bootc/storage", "/run/bootc/mounts/rootfs"] {
        let mounts =
            fs::read_to_string("/proc/mounts").map_err(|e| format!("/proc/mounts: {e}"))?;
        if mounts
            .lines()
            .any(|line| line.split(' ').nth(1) == Some(place))
        {
            command("umount", &["--recursive", place], None)?;
        }
    }
    if Path::new(&format!("/dev/mapper/{OPENED}")).exists() {
        command("cryptsetup", &["close", OPENED], None)?;
    }
    luks::close();
    Ok(())
}

fn write(path: &Path, content: &str) -> Result<(), String> {
    fs::write(path, content).map_err(|e| format!("{}: {e}", path.display()))
}

fn text(path: &Path) -> Result<&str, String> {
    path.to_str()
        .ok_or_else(|| format!("{}: strange name", path.display()))
}

fn log(line: &str) {
    if let Ok(mut file) = OpenOptions::new().append(true).create(true).open(LOG) {
        let _ = writeln!(file, "{line}");
    }
}

/// Runs a program, and returns whether it worked and what it said. Both go to the log too.
fn output(program: &str, args: &[&str]) -> Result<(bool, String), String> {
    log(&format!("\n> {program} {}", args.join(" ")));
    let out = Command::new(program)
        .args(args)
        .env("LC_ALL", "C.UTF-8")
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("{program}: {e}"))?;
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    log(&said);
    Ok((out.status.success(), said))
}

/// Runs a program and adds what it prints to the log. What goes to its input is never logged.
pub(crate) fn command(program: &str, args: &[&str], input: Option<&str>) -> Result<(), String> {
    let error = |e: std::io::Error| format!("{program}: {e}");
    let mut log = OpenOptions::new()
        .append(true)
        .create(true)
        .open(LOG)
        .map_err(error)?;
    writeln!(log, "\n> {program} {}", args.join(" ")).map_err(error)?;
    let mut child = Command::new(program)
        .args(args)
        .env("LC_ALL", "C.UTF-8")
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(log.try_clone().map_err(error)?)
        .stderr(log)
        .spawn()
        .map_err(error)?;
    // Wait even if the program closed its input, because its exit status says why.
    let written = match (input, child.stdin.take()) {
        (Some(input), Some(mut stdin)) => stdin.write_all(input.as_bytes()),
        _ => Ok(()),
    };
    let status = child.wait().map_err(error)?;
    if !status.success() {
        return Err(format!(
            "{program} {} failed ({status})",
            args.first().unwrap_or(&"")
        ));
    }
    written.map_err(error)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adds_home_without_overriding_existing_mounts() {
        let existing = "# disk mounts\nUUID=123 /boot ext4 defaults 0 2";
        let added = "UUID=456 /var/home btrfs subvolid=256 0 0\n";
        assert_eq!(
            home_fstab(existing.into(), added),
            Ok(format!("{existing}\n{added}"))
        );
        assert_eq!(home_fstab(String::new(), added), Ok(added.into()));
        assert!(home_fstab(added.into(), added).is_err());
        assert!(home_fstab("UUID=123 /home ext4 defaults 0 2\n".into(), added).is_err());
        assert!(home_fstab(format!("# {added}"), added).is_ok());
        assert!(valid_home_uuid("f74d5006-5f38-471a-b7ef-da4adda5cce2"));
        assert!(!valid_home_uuid("../home"));
    }

    #[test]
    fn makes_recovery_keys() {
        let key = recovery_key();
        let groups: Vec<&str> = key.split('-').collect();
        assert_eq!(groups.len(), 8, "{key}");
        for group in groups {
            assert_eq!(group.len(), 8, "{key}");
            assert!(
                group.chars().all(|c| "cbdefghijklnrtuv".contains(c)),
                "{key}"
            );
        }
        assert_ne!(key, recovery_key());
        let args = beside_args(DOWNLOAD, Some("1234"));
        assert_eq!(args.last().map(String::as_str), Some(TARGET));
        assert!(args.contains(&"rd.luks.uuid=1234".to_owned()));
        assert!(
            !beside_args(DOWNLOAD, None)
                .iter()
                .any(|a| a.contains("luks"))
        );
    }

    #[test]
    fn finds_other_systems() {
        let efi = std::env::temp_dir().join(format!("adamite-efi-{}", std::process::id()));
        for file in [
            "EFI/Microsoft/Boot/bootmgfw.efi",
            "EFI/ubuntu/shimx64.efi",
            "EFI/arch/grubx64.efi",
            "EFI/fedora/shimx64.efi",
            "EFI/Boot/bootx64.efi",
            "EFI/empty/readme.txt",
            "EFI/opensuse/grub.efi",
            "EFI/opensuse/shim.efi",
            "EFI/systemd/systemd-bootx64.efi",
            "EFI/limine/BOOTX64.EFI",
        ] {
            let path = efi.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "").unwrap();
        }
        let menu = other_systems(&efi, "AB12-CD34", None);
        let with_fedora = other_systems(&efi, "AB12-CD34", Some("Bazzite"));
        fs::remove_dir_all(&efi).unwrap();
        assert!(with_fedora.contains("menuentry 'Bazzite' {"));
        assert!(with_fedora.contains("chainloader /EFI/fedora/shimx64.efi"));
        let titles: Vec<&str> = menu
            .lines()
            .filter(|l| l.starts_with("menuentry"))
            .collect();
        assert_eq!(
            titles,
            [
                "menuentry 'Arch' {",
                "menuentry 'Limine' {",
                "menuentry 'Linux' {",
                "menuentry 'Ubuntu' {",
                "menuentry 'Windows' {",
                "menuentry 'openSUSE' {",
            ]
        );
        assert!(menu.contains("chainloader /EFI/opensuse/shim.efi"));
        assert!(menu.contains("chainloader /EFI/systemd/systemd-bootx64.efi"));
        assert!(menu.contains("chainloader /EFI/ubuntu/shimx64.efi"));
        assert!(menu.contains("search --no-floppy --fs-uuid --set=root AB12-CD34"));
        assert!(menu.starts_with("set timeout_style=menu"));
        assert_eq!(other_systems(Path::new("/nonexistent"), "x", None), "");
    }

    #[test]
    fn exact_bootc_arguments() {
        for (source, from) in [
            (DOWNLOAD, "docker://ghcr.io/adamitelinux/adamite:latest"),
            (PACKED, "oci:/run/adamite-live-image:adamite"),
        ] {
            assert_eq!(
                bootc_args("/dev/disk/by-diskseq/4", source).join(" "),
                format!(
                    "install to-disk --wipe --filesystem btrfs --source-imgref {from} \
                     --target-imgref ghcr.io/adamitelinux/adamite:latest --skip-fetch-check /dev/disk/by-diskseq/4"
                )
            );
        }
    }

    #[test]
    fn keyboard_file() {
        let keymaps = std::env::temp_dir().join(format!("adamite-keymaps-{}", std::process::id()));
        fs::create_dir_all(&keymaps).unwrap();
        fs::write(keymaps.join("br.map.gz"), "").unwrap();
        fs::write(keymaps.join("us-intl.map.gz"), "").unwrap();
        assert_eq!(vconsole("br", "", &keymaps), "KEYMAP=br\nXKBLAYOUT=br\n");
        assert_eq!(
            vconsole("us", "intl", &keymaps),
            "KEYMAP=us-intl\nXKBLAYOUT=us\nXKBVARIANT=intl\n"
        );
        assert_eq!(vconsole("ru", "", &keymaps), "XKBLAYOUT=ru\n");
        fs::remove_dir_all(keymaps).unwrap();
    }

    #[test]
    fn refuses_bad_choices() {
        assert!(check_hostname("my-ally2").is_ok());
        for bad in ["", "-x", "x-", "My PC", "a.b", "x\ny", &"a".repeat(64)] {
            assert!(check_hostname(bad).is_err(), "{bad}");
        }
        assert!(check_layout("br", "").is_ok());
        assert!(check_layout("us", "dvorak-alt-intl").is_ok());
        assert!(check_layout("", "").is_err());
        assert!(check_layout("us\nKEYMAP=x", "").is_err());
        assert!(check_layout("us", "../x").is_err());
        assert!(check_time_zone("UTC").is_ok());
        for bad in [
            "",
            "Nowhere/Town",
            "/etc/passwd",
            "../../../etc/passwd",
            "America",
        ] {
            assert!(check_time_zone(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn finds_the_only_system() {
        let target = std::env::temp_dir().join(format!("adamite-target-{}", std::process::id()));
        let folder = target.join("ostree/deploy/default/deploy");
        assert!(deployment(&target).is_err());
        fs::create_dir_all(folder.join("abc.0")).unwrap();
        fs::write(folder.join("abc.0.origin"), "").unwrap();
        assert_eq!(deployment(&target), Ok(folder.join("abc.0")));
        fs::create_dir(folder.join("def.0")).unwrap();
        assert!(deployment(&target).is_err());
        fs::remove_dir_all(target).unwrap();
    }
}
