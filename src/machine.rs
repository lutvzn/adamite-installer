//! What the installer has to know about the PC before it asks anything.

use std::{fs, path::Path, process::Command};

/// The installer runs from memory. Installing takes about 1.5 GB of it.
const MIN_MEMORY_KB: u64 = 3_500_000;
/// Universal Blue's key, which signs Adamite's kernel.
pub const KEY: &str = "/usr/share/adamite-installer/ublue.der";

pub fn enough_memory() -> bool {
    // Without an answer, trying is better than refusing.
    fs::read_to_string("/proc/meminfo")
        .ok()
        .and_then(|info| memory(&info))
        .is_none_or(|kb| kb >= MIN_MEMORY_KB)
}

fn memory(info: &str) -> Option<u64> {
    let line = info
        .lines()
        .find_map(|line| line.strip_prefix("MemTotal:"))?;
    line.trim().strip_suffix(" kB")?.parse().ok()
}

/// Whether there's a TPM 2.0, which can unlock an encrypted disk at boot.
pub fn has_tpm2() -> bool {
    std::fs::read_to_string("/sys/class/tpm/tpm0/tpm_version_major").is_ok_and(|v| v.trim() == "2")
}

/// Whether the PC would refuse to start Adamite: Secure Boot is on, and it doesn't trust the key.
pub fn refuses_adamite() -> bool {
    let mokutil = |args: &[&str]| {
        let output = Command::new("mokutil")
            .args(args)
            .env("LC_ALL", "C")
            .output()
            .ok()?;
        Some(String::from_utf8_lossy(&[output.stdout, output.stderr].concat()).into_owned())
    };
    let Some(state) = mokutil(&["--sb-state"]) else {
        return false;
    };
    refuses(&state, || mokutil(&["--test-key", KEY]).unwrap_or_default())
}

fn refuses(state: &str, key: impl Fn() -> String) -> bool {
    state.contains("SecureBoot enabled") && !key().contains("is already enrolled")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Battery {
    pub percent: u8,
    pub plugged_in: bool,
}

impl Battery {
    pub fn is_low(self) -> bool {
        self.percent < 30 && !self.plugged_in
    }
}

pub fn battery() -> Option<Battery> {
    battery_in(Path::new("/sys/class/power_supply"))
}

fn battery_in(folder: &Path) -> Option<Battery> {
    fs::read_dir(folder).ok()?.flatten().find_map(|entry| {
        let read = |file| fs::read_to_string(entry.path().join(file)).unwrap_or_default();
        // Controllers and mice have the scope "Device".
        if read("type").trim() != "Battery" || read("scope").trim() == "Device" {
            return None;
        }
        Some(Battery {
            percent: read("capacity").trim().parse().ok()?,
            plugged_in: read("status").trim() != "Discharging",
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_memory() {
        assert_eq!(
            memory("MemTotal:       16123456 kB\nMemFree: 1 kB\n"),
            Some(16_123_456)
        );
        assert_eq!(memory("nonsense"), None);
    }

    #[test]
    fn secure_boot() {
        let (on, off) = (
            "SecureBoot enabled\n",
            "SecureBoot disabled\nPlatform is in Setup Mode\n",
        );
        let (known, unknown) = ("key.der is already enrolled\n", "key.der is not enrolled\n");
        assert!(refuses(on, || unknown.into()));
        assert!(refuses(on, String::new));
        assert!(!refuses(on, || known.into()));
        assert!(!refuses(off, || unknown.into()));
        assert!(!refuses(
            "EFI variables are not supported on this system\n",
            || unknown.into()
        ));
    }

    #[test]
    fn finds_the_battery() {
        let folder = std::env::temp_dir().join(format!("adamite-battery-{}", std::process::id()));
        let add = |name: &str, files: &[(&str, &str)]| {
            fs::create_dir_all(folder.join(name)).unwrap();
            for (file, text) in files {
                fs::write(folder.join(name).join(file), format!("{text}\n")).unwrap();
            }
        };
        assert_eq!(battery_in(&folder), None);
        add("AC", &[("type", "Mains")]);
        add(
            "pad",
            &[("type", "Battery"), ("scope", "Device"), ("capacity", "5")],
        );
        assert_eq!(battery_in(&folder), None);
        add(
            "BAT0",
            &[
                ("type", "Battery"),
                ("capacity", "29"),
                ("status", "Discharging"),
            ],
        );
        let battery = battery_in(&folder).unwrap();
        assert!(battery.is_low());
        assert!(
            !Battery {
                plugged_in: true,
                ..battery
            }
            .is_low()
        );
        fs::remove_dir_all(folder).unwrap();
    }
}
