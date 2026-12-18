//! The internet connection, through NetworkManager's nmcli.

use std::fs::{self, DirBuilder, File, OpenOptions, Permissions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::process::{self, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

const CONNECTIONS: &str = "NetworkManager/system-connections";
const MAX_KEYFILE: u64 = 1024 * 1024;
const NO_ACTIVE_WIFI: &str = "The selected Wi-Fi connection is no longer active.";
const NO_KEYFILE: &str = "The selected Wi-Fi connection has no supported saved profile.";

/// A snapshot of the selected Wi-Fi keyfile, including any system-owned secrets it contains.
pub struct Profile {
    uuid: String,
    keyfile: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Wifi {
    pub name: String,
    pub signal: u8,
    pub secured: bool,
}

fn nmcli(args: &[&str]) -> Result<String, String> {
    let out = Command::new("nmcli")
        .args(args)
        .env("LC_ALL", "C.UTF-8")
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("nmcli: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        // nmcli's own message, such as "Secrets were required, but not provided."
        let why = String::from_utf8_lossy(&out.stderr);
        Err(why.trim().trim_start_matches("Error: ").to_owned())
    }
}

/// What it's connected through, if it can reach the internet.
pub fn connected() -> Option<String> {
    let state = nmcli(&["-t", "-g", "CONNECTIVITY", "general"]).ok()?;
    if state.trim() != "full" {
        return None;
    }
    let active = nmcli(&["-t", "-g", "NAME,TYPE", "connection", "show", "--active"]).ok()?;
    active
        .lines()
        .map(fields)
        .find(|f| f.get(1).is_some_and(|t| t != "loopback" && t != "bridge"))
        .and_then(|f| f.into_iter().next())
        .or(Some(String::new()))
}

/// The Wi-Fi networks in reach, the strongest first, each name once.
pub fn wifis() -> Vec<Wifi> {
    nmcli(&["-t", "-g", "SSID,SIGNAL,SECURITY", "device", "wifi", "list"])
        .map(|list| parse_wifis(&list))
        .unwrap_or_default()
}

pub fn connect(wifi: &Wifi, password: &str) -> Result<(), String> {
    let mut args = vec!["device", "wifi", "connect", &wifi.name];
    // passwd-file only works with "connection up" on a profile that already exists.
    if wifi.secured {
        args.extend(["password", password]);
    }
    nmcli(&args).map(drop).map_err(|why| {
        // What nmcli says for a wrong password.
        if why.contains("Secrets were required") {
            "The password is wrong.".into()
        } else if wifi.secured {
            // For example, nmcli may quote an invalid password in its error.
            "Could not connect to the Wi-Fi network.".into()
        } else {
            why
        }
    })
}

/// Only offer to keep the current Wi-Fi connection when that's unambiguous.
pub fn active_wifi() -> Option<String> {
    let active = active_connections().ok()?;
    let mut rows = active_wifi_rows(&active);
    let (uuid, file) = rows.next()?;
    keyfile_storage(Path::new(&file))?;
    rows.next().is_none().then_some(uuid)
}

/// Capture just the selected, still-active on-disk Wi-Fi profile.
pub fn profile(uuid: &str) -> Result<Profile, String> {
    let active = active_connections()?;
    let filename = active_wifi_rows(&active)
        .find(|(active_uuid, _)| active_uuid == uuid)
        .map(|(_, filename)| filename)
        .ok_or(NO_ACTIVE_WIFI)?;
    let path = Path::new(&filename);
    let storage = keyfile_storage(path).ok_or(NO_KEYFILE)?;
    for dir in [
        storage.to_path_buf(),
        storage.join("NetworkManager"),
        storage.join(CONNECTIONS),
    ] {
        checked_directory(&dir, 0).map_err(|_| NO_KEYFILE)?;
    }
    let keyfile = read_keyfile(path, 0).map_err(|_| NO_KEYFILE)?;
    let keyfile = autoconnect_keyfile(&keyfile, uuid).ok_or(NO_KEYFILE)?;
    // Detect a disconnect or profile replacement while the snapshot was taken.
    let active = active_connections()?;
    if !active_wifi_rows(&active).any(|(id, file)| id == uuid && file == filename) {
        return Err(NO_ACTIVE_WIFI.into());
    }
    Ok(Profile {
        uuid: uuid.into(),
        keyfile,
    })
}

fn active_connections() -> Result<String, String> {
    nmcli(&[
        "-g",
        "UUID,TYPE,STATE,FILENAME",
        "connection",
        "show",
        "--active",
    ])
    .map_err(|_| "Could not check the active Wi-Fi connection.".into())
}

fn active_wifi_rows(active: &str) -> impl Iterator<Item = (String, String)> + '_ {
    active.lines().filter_map(|line| {
        let [uuid, kind, state, filename] = fields(line).try_into().ok()?;
        (valid_uuid(&uuid) && wifi_type(&kind) && state == "activated").then_some((uuid, filename))
    })
}

fn valid_uuid(uuid: &str) -> bool {
    uuid.len() == 36
        && uuid.bytes().enumerate().all(|(i, byte)| match i {
            8 | 13 | 18 | 23 => byte == b'-',
            _ => byte.is_ascii_hexdigit(),
        })
}

fn wifi_type(kind: &str) -> bool {
    matches!(kind, "wifi" | "802-11-wireless")
}

fn keyfile_storage(path: &Path) -> Option<&'static Path> {
    let parent = path.parent()?;
    [Path::new("/etc"), Path::new("/run")]
        .into_iter()
        .find(|storage| parent == storage.join(CONNECTIONS))
}

fn checked_directory(path: &Path, owner: u32) -> io::Result<()> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_dir() || meta.uid() != owner || meta.mode() & 0o022 != 0 {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(())
}

fn read_keyfile(path: &Path, owner: u32) -> io::Result<String> {
    // Linux O_NONBLOCK prevents a substituted FIFO from hanging open(). The
    // parent directories are already checked; only their owner can replace entries.
    const O_NONBLOCK: i32 = 0o4000;
    let before = fs::symlink_metadata(path)?;
    if !before.is_file() || before.uid() != owner || before.mode() & 0o077 != 0 {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    if (meta.dev(), meta.ino()) != (before.dev(), before.ino())
        || !meta.is_file()
        || meta.uid() != owner
        || meta.mode() & 0o077 != 0
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let mut text = String::new();
    file.take(MAX_KEYFILE + 1).read_to_string(&mut text)?;
    if text.len() as u64 > MAX_KEYFILE || text.contains('\0') {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(text)
}

fn autoconnect_keyfile(input: &str, uuid: &str) -> Option<String> {
    let mut output = String::with_capacity(input.len());
    let mut group = "";
    let mut connection = false;
    let mut matched_uuid = false;
    let mut matched_type = false;
    for line in input.lines() {
        let trimmed = line.trim();
        if let Some(name) = trimmed
            .strip_prefix('[')
            .and_then(|name| name.strip_suffix(']'))
        {
            group = name;
            if group == "connection" && std::mem::replace(&mut connection, true) {
                return None;
            }
        }
        if group == ".nmmeta" {
            // Runtime files can carry bookkeeping that isn't valid on the installed system.
            if let Some((key, value)) = trimmed.split_once('=')
                && matches!(key.trim(), "nm-generated" | "volatile" | "external")
                && !matches!(value.trim(), "false" | "0")
            {
                return None;
            }
            continue;
        }
        if group == "connection"
            && let Some((key, value)) = trimmed.split_once('=')
        {
            match key.trim() {
                "uuid" if !matched_uuid && value.trim() == uuid => matched_uuid = true,
                "type" if !matched_type && wifi_type(value.trim()) => matched_type = true,
                "uuid" | "type" => return None,
                "autoconnect" => continue,
                _ => {}
            }
        }
        output.push_str(line);
        output.push('\n');
        if group == "connection" && trimmed == "[connection]" {
            output.push_str("autoconnect=true\n");
        }
    }
    (matched_uuid && matched_type).then_some(output)
}

impl Profile {
    /// Install the saved profile without replacing a file in the target connection directory.
    pub fn install(&self, root: &Path) -> Result<(), String> {
        self.write_to(root).map_err(|error| {
            if error.kind() == io::ErrorKind::AlreadyExists {
                "The installed system already has this Wi-Fi profile.".into()
            } else {
                "Could not save the Wi-Fi profile to the installed system.".into()
            }
        })
    }

    fn write_to(&self, root: &Path) -> io::Result<()> {
        unsafe extern "C" {
            fn geteuid() -> u32;
        }
        // SAFETY: geteuid takes no arguments and has no safety preconditions.
        let owner = unsafe { geteuid() };
        checked_directory(root, owner)?;
        let mut dir = root.to_path_buf();
        for (part, mode) in [
            ("etc", 0o755),
            ("NetworkManager", 0o755),
            ("system-connections", 0o700),
        ] {
            dir.push(part);
            match DirBuilder::new().mode(mode).create(&dir) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
            checked_directory(&dir, owner)?;
        }

        // Publish the completed file atomically, without replacing an existing file or symlink.
        static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);
        let (mut file, temp) = loop {
            let id = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
            let temp = dir.join(format!(".adamite-{}-{id}.tmp", process::id()));
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&temp)
            {
                Ok(file) => break (file, temp),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
        };
        let destination = dir.join(format!("adamite-{}.nmconnection", self.uuid));
        let result = (|| {
            file.set_permissions(Permissions::from_mode(0o600))?;
            file.write_all(self.keyfile.as_bytes())?;
            file.sync_all()?;
            fs::hard_link(&temp, destination)
        })();
        let _ = fs::remove_file(temp);
        result?;
        File::open(dir)?.sync_all()
    }
}

/// nmcli's terse lines: fields split by `:`, which a name has as `\:`.
fn fields(line: &str) -> Vec<String> {
    let mut all = vec![String::new()];
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => all.last_mut().unwrap().extend(chars.next()),
            ':' => all.push(String::new()),
            c => all.last_mut().unwrap().push(c),
        }
    }
    all
}

fn parse_wifis(list: &str) -> Vec<Wifi> {
    let mut wifis: Vec<Wifi> = list
        .lines()
        .map(fields)
        .filter_map(|f| match &f[..] {
            // Hidden networks have no name to show.
            [name, signal, security] if !name.is_empty() => Some(Wifi {
                name: name.clone(),
                signal: signal.parse().unwrap_or(0),
                secured: !security.is_empty() && security != "--",
            }),
            _ => None,
        })
        .collect();
    // One name can have several access points. The strongest stays.
    wifis.sort_by_key(|w| std::cmp::Reverse(w.signal));
    let mut seen = Vec::new();
    wifis.retain(|w| {
        let new = !seen.contains(&w.name);
        seen.push(w.name.clone());
        new
    });
    wifis
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    const UUID: &str = "01234567-89ab-cdef-0123-456789abcdef";
    const OTHER_UUID: &str = "76543210-ab89-fedc-3210-fedcba987654";

    fn fixture() -> String {
        format!(
            "[connection]\nid=Example\nuuid={UUID}\ntype=wifi\n\
             autoconnect=false\n[wifi]\nssid=Example\n\
             [wifi-security]\nkey-mgmt=wpa-psk\npsk=fake-password\n\
             [ipv4]\nmethod=auto\n"
        )
    }

    struct TestRoot(PathBuf);

    impl TestRoot {
        fn new() -> Self {
            let time = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
            let path = std::env::temp_dir().join(format!(
                "adamite-network-test-{}-{}",
                process::id(),
                time.as_nanos()
            ));
            DirBuilder::new().mode(0o700).create(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TestRoot {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn terse_lines() {
        let list =
            "Home\\:5G:30:WPA2\nCafe:40:\nHome\\:5G:80:WPA2\n:90:WPA2\nBack\\\\slash:55:--\n";
        let wifis = parse_wifis(list);
        let names: Vec<_> = wifis.iter().map(|w| (w.name.as_str(), w.secured)).collect();
        assert_eq!(
            names,
            [("Home:5G", true), ("Back\\slash", false), ("Cafe", false)]
        );
        assert_eq!(wifis[0].signal, 80);
    }

    #[test]
    fn only_activated_wifi_rows_and_supported_keyfile_paths() {
        let active = format!(
            "{OTHER_UUID}:802-3-ethernet:activated:/etc/{CONNECTIONS}/Wired.nmconnection\n\
             {OTHER_UUID}:wifi:activating:/etc/{CONNECTIONS}/Connecting.nmconnection\n\
             invalid:wifi:activated:/etc/{CONNECTIONS}/Invalid.nmconnection\n\
             {UUID}:802-11-wireless:activated:/run/{CONNECTIONS}/Home\\:5G.nmconnection\n"
        );
        let rows: Vec<_> = active_wifi_rows(&active).collect();
        let file = format!("/run/{CONNECTIONS}/Home:5G.nmconnection");
        assert_eq!(rows, [(UUID.into(), file.clone())]);
        assert_eq!(keyfile_storage(Path::new(&file)), Some(Path::new("/run")));
        assert_eq!(
            keyfile_storage(Path::new(&format!("/etc/{CONNECTIONS}/Home"))),
            Some(Path::new("/etc"))
        );
        assert_eq!(
            keyfile_storage(Path::new(&format!("/etc/{CONNECTIONS}/../Home"))),
            None
        );
        assert_eq!(keyfile_storage(Path::new("/tmp/Home.nmconnection")), None);
    }

    #[test]
    fn keyfile_conversion_keeps_settings_and_checks_identity() {
        let source = format!("{}[.nmmeta]\nshadowed-storage=/run/unused\n", fixture());
        assert_eq!(
            autoconnect_keyfile(&source, UUID).unwrap(),
            fixture().replace(
                &format!("[connection]\nid=Example\nuuid={UUID}\ntype=wifi\nautoconnect=false"),
                &format!("[connection]\nautoconnect=true\nid=Example\nuuid={UUID}\ntype=wifi")
            )
        );
        assert!(autoconnect_keyfile(&source, OTHER_UUID).is_none());
        assert!(autoconnect_keyfile(&source.replace("type=wifi", "type=ethernet"), UUID).is_none());
        assert!(autoconnect_keyfile(&format!("{source}volatile=true\n"), UUID).is_none());
    }

    #[test]
    fn install_is_private_and_never_overwrites() {
        fn assert_send<T: Send>() {}
        assert_send::<Profile>();
        let root = TestRoot::new();
        let keyfile = autoconnect_keyfile(&fixture(), UUID).unwrap();
        let profile = Profile {
            uuid: UUID.into(),
            keyfile: keyfile.clone(),
        };
        profile.install(&root.0).unwrap();
        let directory = root.0.join("etc").join(CONNECTIONS);
        let destination = directory.join(format!("adamite-{UUID}.nmconnection"));
        let meta = destination.metadata().unwrap();
        assert_eq!(meta.mode() & 0o777, 0o600);
        assert_eq!(read_keyfile(&destination, meta.uid()).unwrap(), keyfile);
        assert!(profile.install(&root.0).is_err());
        assert_eq!(directory.read_dir().unwrap().count(), 1);
        assert_eq!(fs::read_to_string(&destination).unwrap(), keyfile);

        fs::set_permissions(&destination, Permissions::from_mode(0o644)).unwrap();
        assert!(read_keyfile(&destination, meta.uid()).is_err());
        let link = directory.join("alias");
        symlink(&destination, &link).unwrap();
        fs::set_permissions(&destination, Permissions::from_mode(0o600)).unwrap();
        assert!(read_keyfile(&link, meta.uid()).is_err());

        let another_root = TestRoot::new();
        symlink(root.0.join("etc"), another_root.0.join("etc")).unwrap();
        assert!(profile.install(&another_root.0).is_err());
        assert_eq!(directory.read_dir().unwrap().count(), 2);
    }
}
