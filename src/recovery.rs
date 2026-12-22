//! Recovery runs on an existing system, without calling the installer partitioning or user setup.

use crate::{
    disk::Disk,
    editor::EFI,
    firmware,
    install::{Step, can_install_offline, command, set_type},
    interrupted, source,
};
use serde_json::Value;
use std::{
    fs::{self, DirBuilder},
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
};

const STATEROOT: &str = "ostree/deploy/default";
const HOME: &str = "ostree/deploy/default/var/home";
const REPO: &str = "ostree/repo";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Recovery {
    Interrupted {
        esp: u32,
        original: u32,
    },
    Firmware {
        esp: u32,
        uuid: String,
        label: String,
    },
    Reinstall {
        root: u32,
        system: System,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct System {
    uuid: String,
    deployment: String,
    origin: String,
}

impl Recovery {
    pub fn words(&self) -> (String, String) {
        match self {
            Self::Interrupted { original, .. } => (
                "Repair an interrupted installation".into(),
                format!("Restore partition {original} as an EFI system partition."),
            ),
            Self::Firmware { esp, label, .. } => (
                format!("Restore the {label} boot entry"),
                format!(
                    "Add the missing entry for EFI partition {esp} so the firmware tries it first."
                ),
            ),
            Self::Reinstall { root, .. } => (
                "Reinstall Adamite and keep your files".into(),
                format!(
                    "Use the image on this USB stick to redeploy Adamite on partition {root}, \
                     keeping your accounts and home folders. Back up your files first."
                ),
            ),
        }
    }
}

/// Probe only unmounted partitions, with no journal replay on Btrfs.
pub fn options(disk: &Disk) -> Vec<Recovery> {
    let mut found = Vec::new();
    if !matches!(disk.is_unchanged(), Ok(true)) {
        return found;
    }
    for part in &disk.parts {
        let number = part.number;
        if part.kind == "EFI System" && part.fstype == "vfat" {
            let _ = mounted(&disk.partition(number), FAT_RO, |mount| {
                if let Some(original) = interrupted::pending(disk, number, mount) {
                    found.push(Recovery::Interrupted {
                        esp: number,
                        original,
                    });
                }
                if let Ok((uuid, entries)) = firmware::missing(disk, number, mount) {
                    found.extend(entries.into_iter().map(|entry| Recovery::Firmware {
                        esp: number,
                        uuid: uuid.clone(),
                        label: entry.label,
                    }));
                }
                Ok(())
            });
        } else if part.fstype == "btrfs"
            && can_install_offline()
            && let Ok(system) = mounted(&disk.partition(number), BTRFS_RO, system)
        {
            found.push(Recovery::Reinstall {
                root: number,
                system,
            });
        }
    }
    found
}

pub(crate) fn run(
    disk: &Disk,
    action: &Recovery,
    step: &mut impl FnMut(Step),
) -> Result<(), String> {
    unchanged(disk)?;
    match action {
        Recovery::Interrupted { esp, original } => finish_switch(disk, *esp, *original, step),
        Recovery::Firmware { esp, uuid, label } => {
            firmware::check_access()?;
            // Read the loader and current firmware state again; the row may be stale.
            let entry = mounted(&disk.partition(*esp), FAT_RO, |mount| {
                let (current_uuid, entries) = firmware::missing(disk, *esp, mount)?;
                if current_uuid != *uuid {
                    return Err(changed());
                }
                entries
                    .into_iter()
                    .find(|entry| entry.label == *label)
                    .ok_or_else(changed)
            })?;
            unchanged(disk)?;
            if firmware::partition_uuid(disk, *esp)? != *uuid {
                return Err(changed());
            }
            step(Step::SettingUp);
            firmware::restore(disk, *esp, &entry)?;
            step(Step::Finishing);
            Ok(())
        }
        Recovery::Reinstall { root, system } => reinstall(disk, *root, system, step),
    }
}

fn changed() -> String {
    "The disk or recovery option changed. Choose it again.".into()
}

fn unchanged(disk: &Disk) -> Result<(), String> {
    disk.is_unchanged()?.then_some(()).ok_or_else(changed)
}

fn finish_switch(
    disk: &Disk,
    esp: u32,
    original: u32,
    step: &mut impl FnMut(Step),
) -> Result<(), String> {
    let partition = disk.partition(esp);
    let validate = |disk: &Disk, mount: &Path| {
        (interrupted::pending(disk, esp, mount) == Some(original))
            .then_some(())
            .ok_or_else(changed)
    };
    mounted(&partition, FAT_RO, |mount| validate(disk, mount))?;
    unchanged(disk)?;
    step(Step::SettingUp);
    if disk
        .parts
        .iter()
        .any(|p| p.number == original && p.kind != "EFI System")
    {
        set_type(disk, original, EFI)?;
    }
    let current = disk.refreshed().ok_or_else(changed)?;
    if !current
        .parts
        .iter()
        .any(|p| p.number == original && p.kind == "EFI System")
    {
        return Err("The original EFI partition hasn't been restored.".into());
    }
    step(Step::Finishing);
    mounted(&partition, FAT_RW, |mount| {
        validate(&current, mount)?;
        interrupted::clear(mount)
    })
}

const FAT_RO: &[&str] = &["-t", "vfat", "-o", "ro,nosuid,nodev,noexec"];
const FAT_RW: &[&str] = &["-t", "vfat", "-o", "rw,nosuid,nodev,noexec"];
const BTRFS_RO: &[&str] = &[
    "-t",
    "btrfs",
    "-o",
    "ro,rescue=nologreplay,subvolid=5,nosuid,nodev,noexec",
];
// OSTree runs semodule from the new deployment inside its own sandbox.
const BTRFS_RW: &[&str] = &["-t", "btrfs", "-o", "rw,subvolid=5,nosuid,nodev,exec"];

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Result<Self, String> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = PathBuf::from(format!(
            "/run/adamite-recovery-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        DirBuilder::new()
            .mode(0o700)
            .create(&path)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(Self(path))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_file(self.0.join("origin"));
        let _ = fs::remove_file(self.0.join("commit"));
        let _ = fs::remove_dir(self.0.join("mount"));
        let _ = fs::remove_dir(&self.0);
    }
}

fn mounted<T>(
    partition: &str,
    flags: &[&str],
    work: impl FnOnce(&Path) -> Result<T, String>,
) -> Result<T, String> {
    let scratch = Scratch::new()?;
    let mount = scratch.0.join("mount");
    fs::create_dir(&mount).map_err(|e| e.to_string())?;
    let at = mount.to_str().unwrap();
    let args: Vec<_> = flags.iter().copied().chain([partition, at]).collect();
    command("mount", &args, None)?;
    let result = work(&mount);
    command("umount", &[at], None)?;
    result
}

fn reinstall(
    disk: &Disk,
    root: u32,
    expected: &System,
    step: &mut impl FnMut(Step),
) -> Result<(), String> {
    let partition = disk.partition(root);
    let image = source::prepare_stick()?;
    unchanged(disk)?;
    mounted(&partition, BTRFS_RO, |mount| {
        (&system(mount)? == expected)
            .then_some(())
            .ok_or_else(changed)
    })?;
    unchanged(disk)?;
    step(Step::Copying);
    mounted(&partition, BTRFS_RW, |mount| {
        if &system(mount)? != expected {
            return Err(changed());
        }
        redeploy(mount, &image, expected, step)
    })
}

fn system(mount: &Path) -> Result<System, String> {
    for directory in [REPO, HOME, "boot/grub2"] {
        real_path(mount, directory, true)?;
    }
    real_path(mount, "boot/grub2/grub.cfg", false)?;
    real_path(mount, "ostree/repo/config", false)?;
    let repo = format!("--repo={}", mount.join(REPO).display());
    if read_command("ostree", &[&repo, "config", "get", "sysroot.bootloader"])?.trim() != "none" {
        return Err("Reinstall needs an existing Adamite GRUB configuration.".into());
    }
    let devices = read_command(
        "btrfs",
        &["filesystem", "show", "--raw", mount.to_str().unwrap()],
    )?;
    if !devices
        .lines()
        .any(|line| line.trim_start().starts_with("Total devices 1 "))
    {
        return Err("Reinstall needs an Adamite installation on a single partition.".into());
    }
    let info = deployments(mount)?;
    let first = info.first().ok_or_else(changed)?;
    let deployment = deployment_name(first).ok_or_else(changed)?;
    if first["staged"].as_bool() != Some(false) || first["stateroot"] != "default" {
        return Err(changed());
    }
    let origin_file = format!("{STATEROOT}/deploy/{deployment}.origin");
    let origin =
        fs::read_to_string(real_path(mount, &origin_file, false)?).map_err(|_| changed())?;
    let origin = origin
        .lines()
        .find_map(|line| line.strip_prefix("container-image-reference="))
        .filter(|reference| {
            matches!(
                *reference,
                "ostree-unverified-registry:ghcr.io/adamitelinux/adamite:latest"
                    | "ostree-unverified-registry:ghcr.io/adamitelinux/adamite:experimental"
            )
        })
        .ok_or("This partition doesn't have a supported Adamite installation.")?;
    let uuid = read_command(
        "findmnt",
        &["-n", "-o", "UUID", "--mountpoint", mount.to_str().unwrap()],
    )?;
    let uuid = uuid.trim();
    if uuid.is_empty() {
        return Err(changed());
    }
    Ok(System {
        uuid: uuid.into(),
        deployment,
        origin: origin.into(),
    })
}

fn read_command(program: &str, args: &[&str]) -> Result<String, String> {
    let out = Command::new(program)
        .args(args)
        .env("LC_ALL", "C.UTF-8")
        .output()
        .map_err(|e| format!("{program}: {e}"))?;
    if !out.status.success() {
        return Err(format!("{program} couldn't read the installed system."));
    }
    String::from_utf8(out.stdout).map_err(|_| format!("{program}: invalid output"))
}

fn deployments(mount: &Path) -> Result<Vec<Value>, String> {
    let sysroot = format!("--sysroot={}", mount.display());
    let text = read_command("ostree", &["admin", "status", &sysroot, "--json"])?;
    let value: Value = serde_json::from_str(&text).map_err(|_| changed())?;
    value["deployments"].as_array().cloned().ok_or_else(changed)
}

fn checksum(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn deployment_name(value: &Value) -> Option<String> {
    let commit = value["checksum"].as_str().filter(|name| checksum(name))?;
    Some(format!("{commit}.{}", value["serial"].as_u64()?))
}

fn real_path(root: &Path, relative: &str, directory: bool) -> Result<PathBuf, String> {
    let mut path = root.to_owned();
    let mut parts = relative.split('/').peekable();
    while let Some(part) = parts.next() {
        path.push(part);
        let kind = fs::symlink_metadata(&path)
            .map_err(|_| changed())?
            .file_type();
        if !(if directory || parts.peek().is_some() {
            kind.is_dir()
        } else {
            kind.is_file()
        }) {
            return Err(changed());
        }
    }
    Ok(path)
}

fn redeploy(
    mount: &Path,
    image: &str,
    expected: &System,
    step: &mut impl FnMut(Step),
) -> Result<(), String> {
    let scratch = Scratch::new()?;
    let origin = scratch.0.join("origin");
    let digest = scratch.0.join("commit");
    fs::write(
        &origin,
        format!("[origin]\ncontainer-image-reference={}\n", expected.origin),
    )
    .map_err(|e| e.to_string())?;
    let before = deployments(mount)?;
    let passwd = accounts(mount, &expected.deployment)?;
    let repo = mount.join(REPO);
    let image_dir = image
        .strip_prefix("oci:")
        .and_then(|image| image.rsplit_once(':').map(|(directory, _)| directory))
        .ok_or("Missing USB image.")?;
    let reference = format!("ostree-unverified-image:{image}");
    let pull = ["internals", "ostree-container", "image", "pull"];
    let help = read_command("bootc", &[pull.as_slice(), &["--help"]].concat())?;
    let mut args = pull.to_vec();
    // Older ISO builds use a positional repository, newer bootc uses --repo.
    if help.contains("--repo") {
        args.push("--repo");
    }
    args.extend([
        repo.to_str().unwrap(),
        "--ostree-digestfile",
        digest.to_str().unwrap(),
        &reference,
    ]);
    sandbox_command(mount, &scratch.0, Some(image_dir), "/usr/bin/bootc", &args)?;
    let commit = fs::read_to_string(&digest).map_err(|e| e.to_string())?;
    let commit = commit.trim();
    if !checksum(commit) {
        return Err("The USB image didn't produce an OSTree commit.".into());
    }
    // Import can reuse files already in the repo. Check the stored objects before OSTree
    // checks out the image and runs its SELinux helper.
    let repo = format!("--repo={}", repo.display());
    sandbox_command(
        mount,
        &scratch.0,
        None,
        "/usr/bin/ostree",
        &[&repo, "fsck", "--quiet"],
    )
    .map_err(|_| "The installed OSTree repository didn't pass its integrity check.")?;
    step(Step::SettingUp);
    deploy_command(
        mount,
        &scratch.0,
        &[
            "deploy",
            "--stateroot=default",
            "--retain",
            "--no-prune",
            "--not-as-default",
            "--origin-file",
            origin.to_str().unwrap(),
            commit,
        ],
    )?;
    let after = deployments(mount)?;
    let Some((added, name)) = after.iter().find_map(|entry| {
        let name = deployment_name(entry)?;
        (entry["stateroot"] == "default"
            && entry["checksum"] == commit
            && !before
                .iter()
                .any(|old| deployment_name(old).as_ref() == Some(&name)))
        .then_some((entry, name))
    }) else {
        return Err("The new Adamite deployment couldn't be found.".into());
    };
    let new_accounts = accounts(mount, &name)?;
    if !passwd.iter().all(|account| new_accounts.contains(account)) {
        return Err("The new image couldn't keep the existing accounts. The previous system is still selected.".into());
    }
    let index = added["index"].as_u64().ok_or_else(changed)?.to_string();
    deploy_command(mount, &scratch.0, &["set-default", &index])?;
    step(Step::Finishing);
    Ok(())
}

fn accounts(mount: &Path, deployment: &str) -> Result<Vec<(String, u32, u32, String)>, String> {
    let path = format!("{STATEROOT}/deploy/{deployment}/etc/passwd");
    let passwd = fs::read_to_string(real_path(mount, &path, false)?).map_err(|_| changed())?;
    Ok(passwd
        .lines()
        .filter_map(|line| {
            let parts: Vec<_> = line.split(':').collect();
            if let [name, _, uid, gid, _, home, _] = parts.as_slice()
                && (home.starts_with("/var/home/") || home.starts_with("/home/"))
            {
                Some((
                    (*name).into(),
                    uid.parse().ok()?,
                    gid.parse().ok()?,
                    (*home).into(),
                ))
            } else {
                None
            }
        })
        .collect())
}

/// OSTree can invoke bootloader helpers. Keep the live host read-only, don't expose block devices,
/// and protect the shared home tree even from incidental labeling during the deployment.
fn deploy_command(mount: &Path, scratch: &Path, args: &[&str]) -> Result<(), String> {
    let sysroot = format!("--sysroot={}", mount.display());
    let args = [&["admin", &sysroot][..], args].concat();
    sandbox_command(mount, scratch, None, "/usr/bin/ostree", &args)
}

fn sandbox_command(
    mount: &Path,
    scratch: &Path,
    image: Option<&str>,
    program: &str,
    args: &[&str],
) -> Result<(), String> {
    let home = mount.join(HOME);
    let home = home.to_str().unwrap();
    let mount = mount.to_str().unwrap();
    let scratch = scratch.to_str().unwrap();
    let mut sandbox = vec![
        "--die-with-parent",
        "--unshare-pid",
        "--unshare-net",
        "--ro-bind",
        "/",
        "/",
        "--dev",
        "/dev",
        "--proc",
        "/proc",
        "--ro-bind",
        "/sys",
        "/sys",
        "--tmpfs",
        "/run",
        "--tmpfs",
        "/tmp",
        "--bind",
        mount,
        mount,
        "--ro-bind",
        home,
        home,
        "--bind",
        scratch,
        scratch,
    ];
    if let Some(image) = image {
        sandbox.extend(["--ro-bind", image, image]);
    }
    sandbox.extend(["--", program]);
    sandbox.extend(args);
    command("bwrap", &sandbox, None)
}
