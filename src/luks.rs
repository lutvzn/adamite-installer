//! Other systems' encrypted partitions, opened to see what's on them and to make them smaller.

use std::{
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

const OPENED: &str = "adamite-other";

/// Opens an encrypted partition, read only unless `write`, and returns where. Close it after.
pub fn open(partition: &str, passphrase: &str, write: bool) -> Result<String, String> {
    close();
    let mut args = vec!["open"];
    if !write {
        args.push("--readonly");
    }
    args.extend(["--key-file", "-", partition, OPENED]);
    let mut child = Command::new("cryptsetup")
        .args(&args)
        .env("LC_ALL", "C.UTF-8")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cryptsetup: {e}"))?;
    // Without a newline: it's the passphrase as it's typed at boot.
    let written = child
        .stdin
        .take()
        .expect("stdin is piped")
        .write_all(passphrase.as_bytes());
    let out = child
        .wait_with_output()
        .map_err(|e| format!("cryptsetup: {e}"))?;
    written.map_err(|e| format!("cryptsetup: {e}"))?;
    match out.status.code() {
        Some(0) => Ok(format!("/dev/mapper/{OPENED}")),
        // cryptsetup's code for a wrong passphrase.
        Some(2) => Err("That passphrase doesn't unlock it.".into()),
        _ => Err(format!(
            "It couldn't be unlocked. ({})",
            String::from_utf8_lossy(&out.stderr).trim()
        )),
    }
}

pub fn close() {
    if Path::new(&format!("/dev/mapper/{OPENED}")).exists() {
        let _ = Command::new("cryptsetup").args(["close", OPENED]).status();
    }
}

/// Opens one read only, and returns where, its filesystem, and how many bytes the encryption takes before
/// it. Close it after.
pub fn look(partition: &str, passphrase: &str) -> Result<(String, String, u64), String> {
    let opened = open(partition, passphrase, false)?;
    look_open(partition, &opened)
        .map(|(fstype, header)| (opened, fstype, header))
        .inspect_err(|_| close())
}

/// The filesystem in an opened one, and how many bytes the encryption takes before it.
pub fn look_open(partition: &str, opened: &str) -> Result<(String, u64), String> {
    let header = size(partition)?.saturating_sub(size(opened)?);
    Ok((
        output("blkid", &["-s", "TYPE", "-o", "value", opened])?,
        header,
    ))
}

fn size(device: &str) -> Result<u64, String> {
    output("blockdev", &["--getsize64", device])?
        .parse()
        .map_err(|_| format!("{device} has no size."))
}

fn output(program: &str, args: &[&str]) -> Result<String, String> {
    let out = Command::new(program)
        .args(args)
        .output()
        .map_err(|e| format!("{program}: {e}"))?;
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}
