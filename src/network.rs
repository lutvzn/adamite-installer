//! The internet connection, through NetworkManager's nmcli.

use std::process::{Command, Stdio};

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
    // shortcut: the password is in nmcli's arguments, which other processes can read. Only the live
    // user is there, who can use sudo anyway. Use nmcli's passwd-file through a pipe if that changes.
    if wifi.secured {
        args.extend(["password", password]);
    }
    nmcli(&args).map(drop).map_err(|why| {
        // What nmcli says for a wrong password.
        if why.contains("Secrets were required") {
            "The password is wrong.".into()
        } else {
            why
        }
    })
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
}
