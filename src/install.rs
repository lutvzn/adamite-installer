//! Erases the disk and installs Adamite on it. Runs as root, on the ISO.

use crate::{
    beside::{self, Beside, MIB},
    disk::Disk,
    editor::{Layout, Op},
    user::User,
};
use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
};

const DOWNLOAD: &str = "docker://ghcr.io/lutvzn/adamite:latest";
const UPDATES: &str = "ghcr.io/lutvzn/adamite:latest";
/// Packs the live system the ISO starts, which is Adamite's image, into PACKED. Comes with the image.
const PACK: &str = "/usr/libexec/adamite-live-image";
const PACKED: &str = "oci:/run/adamite-live-image:adamite";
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
    pub source: Source,
    pub how: How,
}

/// What happens to the disk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum How {
    Erase,
    /// Next to what's there, mostly Windows.
    Beside(Beside),
    /// Partitioned by hand.
    Manual(Layout),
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

pub fn install(choices: &Choices, mut on_step: impl FnMut(Step)) -> Result<(), Failure> {
    let mut reached = Step::Checking;
    let result = stay_awake().and_then(|_awake| {
        run(choices, &mut |step| {
            reached = step;
            on_step(step);
        })
    });
    result.map_err(|details| {
        eprintln!("{reached:?}: {details}");
        log(&format!("\nFAILED: {details}"));
        // So that trying again doesn't find the disk in use.
        let _ = unmount();
        Failure {
            reason: match reached {
                // Nothing has run yet, so this is already in plain words.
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
                    Source::Download => "Downloading Adamite to the disk didn't work. Check the internet \
                                         connection, and that the disk is still plugged in."
                        .into(),
                    Source::ThisStick => "Copying Adamite from this USB stick didn't work. This way is \
                                          experimental and needs about 4 GB of free memory. Try downloading \
                                          instead."
                        .into(),
                },
                Step::SettingUp => {
                    "Adamite was copied, but setting up your user didn't work.".into()
                }
                Step::Finishing => {
                    "Adamite was copied, but the disk couldn't be closed properly.".into()
                }
            },
            disk_changed: reached != Step::Checking,
        }
    })
}

fn run(choices: &Choices, on_step: &mut impl FnMut(Step)) -> Result<(), String> {
    on_step(Step::Checking);
    File::create(LOG).map_err(|e| format!("{LOG}: {e}"))?;
    choices.user.check()?;
    check_hostname(&choices.hostname)?;
    check_layout(&choices.layout, &choices.variant)?;
    check_time_zone(&choices.time_zone)?;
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
    };
    if let How::Beside(way) = &choices.how {
        check_efi(&choices.disk.partition(way.esp))?;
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
    let source = || -> Result<&str, String> {
        Ok(match choices.source {
            Source::Download => DOWNLOAD,
            Source::ThisStick => {
                command(PACK, &[], None)?;
                PACKED
            }
        })
    };
    fs::create_dir_all(TARGET).map_err(|e| format!("{TARGET}: {e}"))?;
    match &choices.how {
        How::Erase => {
            on_step(Step::Copying);
            command("bootc", &bootc_args(&choices.disk.path(), source()?), None)?;
            on_step(Step::SettingUp);
            // bootc makes a BIOS boot partition, an EFI one and the system's, in this order.
            command("mount", &[&choices.disk.partition(3), TARGET], None)?;
        }
        How::Beside(_) | How::Manual(_) => {
            on_step(Step::MakingRoom);
            let (part, esp) = match &choices.how {
                How::Beside(way) => (
                    make_room(&choices.disk, way)?,
                    choices.disk.partition(way.esp),
                ),
                How::Manual(layout) => apply(&choices.disk, layout)?,
                How::Erase => unreachable!(),
            };
            on_step(Step::Copying);
            command("mount", &[&part, TARGET], None)?;
            let efi = format!("{TARGET}/boot/efi");
            fs::create_dir_all(&efi).map_err(|e| format!("{efi}: {e}"))?;
            command("mount", &[&esp, &efi], None)?;
            let others = other_systems(Path::new(&efi));
            command("bootc", &beside_args(source()?), None)?;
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
    configure(&root, choices)?;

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

/// Shrinks the other system if it has to, and makes Adamite's partition. Returns that partition.
fn make_room(disk: &Disk, way: &Beside) -> Result<String, String> {
    // In the log, so the old partition table can be put back by hand.
    command("sfdisk", &["--dump", &disk.path()], None)?;
    if let Some((number, size)) = way.shrink {
        let fstype = disk
            .parts
            .iter()
            .find(|p| p.number == number)
            .map(|p| p.fstype.as_str());
        resize(disk, number, size, Some(fstype.unwrap_or("ntfs")), false)?;
    }
    let line = format!(
        "start={}MiB, size={}MiB, type={LINUX}\n",
        way.start / MIB,
        way.size / MIB
    );
    command("sfdisk", &["--append", &disk.path()], Some(&line))?;
    command("udevadm", &["settle"], None)?;
    let number = disk
        .refreshed()
        .and_then(|d| d.parts.into_iter().find(|p| p.start == way.start))
        .ok_or("Adamite's new partition isn't there.")?
        .number;
    let part = disk.partition(number);
    command(
        "mkfs.btrfs",
        &["--force", "--label", "adamite", &part],
        None,
    )?;
    Ok(part)
}

use crate::editor::LINUX;

/// Adamite's boot files go in the EFI partition's fedora folder, so another system's there would be lost.
fn check_efi(partition: &str) -> Result<(), String> {
    let dir = "/run/adamite-look-efi";
    fs::create_dir_all(dir).map_err(|e| format!("{dir}: {e}"))?;
    command("mount", &["-o", "ro", partition, dir], None)?;
    let taken = Path::new(dir).join("EFI/fedora").exists();
    command("umount", &[dir], None)?;
    if taken {
        return Err("The EFI partition has a folder named fedora already, from Fedora or a system based on \
                    it, such as Bazzite. Adamite's boot files would replace it, and that system wouldn't \
                    start any more. Install Adamite on another disk, or change the partitions yourself."
            .into());
    }
    Ok(())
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
    let dir = "/run/adamite-resize";
    let btrfs = |to: &str| -> Result<(), String> {
        fs::create_dir_all(dir).map_err(|e| format!("{dir}: {e}"))?;
        command("mount", &[&part, dir], None)?;
        let done = command("btrfs", &["filesystem", "resize", to, dir], None);
        command("umount", &[dir], None)?;
        done
    };
    let bytes = size.to_string();
    let kib = format!("{}K", size / 1024);
    match (fstype, grow) {
        (None | Some(""), _) => table(),
        (Some("ntfs"), false) => {
            command(
                "ntfsresize",
                &["--no-progress-bar", "--size", &bytes, &part],
                Some("y\n"),
            )?;
            table()
        }
        (Some("ntfs"), true) => {
            table()?;
            command("ntfsresize", &["--no-progress-bar", &part], Some("y\n"))
        }
        (Some("ext4"), false) => {
            command("e2fsck", &["-f", "-y", &part], None)?;
            command("resize2fs", &[&part, &kib], None)?;
            table()
        }
        (Some("ext4"), true) => {
            table()?;
            command("e2fsck", &["-f", "-y", &part], None)?;
            command("resize2fs", &[&part], None)
        }
        (Some("btrfs"), false) => {
            btrfs(&bytes)?;
            table()
        }
        (Some("btrfs"), true) => {
            table()?;
            btrfs("max")
        }
        (Some(other), _) => Err(format!("{other} partitions can't be resized.")),
    }
}

/// A menu entry for each other system on the EFI partition, for GRUB's menu, which then shows for 5
/// seconds instead of staying hidden. Empty if there's none. Adamite's own folder is fedora.
fn other_systems(efi: &Path) -> String {
    let mut found: Vec<(String, String)> = Vec::new();
    for dir in fs::read_dir(efi.join("EFI"))
        .into_iter()
        .flatten()
        .flatten()
    {
        let name = dir.file_name().to_string_lossy().into_owned();
        let (title, loaders): (String, &[&str]) = match name.to_lowercase().as_str() {
            "fedora" | "boot" => continue,
            "microsoft" => ("Windows".into(), &["Boot/bootmgfw.efi"]),
            _ => {
                let mut title = name.clone();
                title[..1].make_ascii_uppercase();
                (title, &["shimx64.efi", "grubx64.efi"])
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
             search --no-floppy --file --set=root {loader}\n  chainloader {loader}\n}}\n"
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

fn beside_args(source: &str) -> [&str; 9] {
    [
        "install",
        "to-filesystem",
        "--skip-finalize",
        "--source-imgref",
        source,
        "--target-imgref",
        UPDATES,
        "--skip-fetch-check",
        TARGET,
    ]
}

/// Whether installing from the USB stick, without the internet, is possible here.
pub fn can_install_offline() -> bool {
    Path::new(PACK).is_file() && Path::new("/run/rootfsbase/usr").is_dir()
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

/// Everything bootc leaves out: the user, the keyboard, the time zone and the language.
fn configure(root: &Path, choices: &Choices) -> Result<(), String> {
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
    chroot(
        &[
            "useradd",
            "--uid",
            &user.uid.to_string(),
            "--gid",
            &user.name,
            "--create-home",
            "--groups",
            "wheel",
            "--comment",
            &user.full_name,
            "--",
            &user.name,
        ],
        None,
    )?;
    // useradd left /etc/shadow labeled like /etc. Where SELinux is enforcing, as in the live system,
    // chpasswd may only replace it once it has its own label again.
    relabel(&["/etc"])?;
    let password = format!(
        "{}:{}
",
        user.name, user.password
    );
    chroot(&["chpasswd"], Some(&password))?;
    relabel(&["/etc", "/var"])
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
fn command(program: &str, args: &[&str], input: Option<&str>) -> Result<(), String> {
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
    fn finds_other_systems() {
        let efi = std::env::temp_dir().join(format!("adamite-efi-{}", std::process::id()));
        for file in [
            "EFI/Microsoft/Boot/bootmgfw.efi",
            "EFI/ubuntu/shimx64.efi",
            "EFI/arch/grubx64.efi",
            "EFI/fedora/shimx64.efi",
            "EFI/Boot/bootx64.efi",
            "EFI/empty/readme.txt",
        ] {
            let path = efi.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "").unwrap();
        }
        let menu = other_systems(&efi);
        fs::remove_dir_all(&efi).unwrap();
        let titles: Vec<&str> = menu
            .lines()
            .filter(|l| l.starts_with("menuentry"))
            .collect();
        assert_eq!(
            titles,
            [
                "menuentry 'Arch' {",
                "menuentry 'Ubuntu' {",
                "menuentry 'Windows' {"
            ]
        );
        assert!(menu.contains("chainloader /EFI/ubuntu/shimx64.efi"));
        assert!(menu.starts_with("set timeout_style=menu"));
        assert_eq!(other_systems(Path::new("/nonexistent")), "");
    }

    #[test]
    fn exact_bootc_arguments() {
        for (source, from) in [
            (DOWNLOAD, "docker://ghcr.io/lutvzn/adamite:latest"),
            (PACKED, "oci:/run/adamite-live-image:adamite"),
        ] {
            assert_eq!(
                bootc_args("/dev/disk/by-diskseq/4", source).join(" "),
                format!(
                    "install to-disk --wipe --filesystem btrfs --source-imgref {from} \
                     --target-imgref ghcr.io/lutvzn/adamite:latest --skip-fetch-check /dev/disk/by-diskseq/4"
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
