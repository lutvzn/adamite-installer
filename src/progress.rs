//! bootc 1.17's install commands have no progress fd. Where there's room, fetch
//! the pinned image into memory first, measuring the compressed bytes as they arrive.

use crate::install::LOG;
use std::{
    fs::{self, DirBuilder, OpenOptions},
    io::Write,
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
    process::{self, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Download {
    pub done: u64,
    pub total: u64,
    pub bytes_per_second: Option<u64>,
}

pub(crate) struct Cache(PathBuf);

impl Cache {
    pub fn reference(&self) -> String {
        format!("oci:{}:adamite", self.0.display())
    }
}

impl Drop for Cache {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn room(total: u64) -> Option<()> {
    let info = fs::read_to_string("/proc/meminfo").ok()?;
    let available = info.lines().find_map(|line| {
        line.strip_prefix("MemAvailable:")?
            .split_whitespace()
            .next()?
            .parse::<u64>()
            .ok()
    })?;
    // Leave 3 GiB for bootc and the live session, and space in tmpfs for metadata.
    let free = Command::new("df")
        .args(["--block-size=1", "--output=avail", "/dev/shm"])
        .output()
        .ok()?;
    let bytes = std::str::from_utf8(&free.stdout)
        .ok()?
        .lines()
        .nth(1)?
        .trim()
        .parse::<u64>()
        .ok()?;
    (free.status.success()
        && available.checked_mul(1024)? >= total.checked_add(3 << 30)?
        && bytes >= total.checked_add(128 << 20)?)
    .then_some(())
}

/// Returns None to stream directly with bootc on machines with little RAM.
pub(crate) fn stage(
    source: &str,
    total: u64,
    report: &mut impl FnMut(Download),
) -> Result<Option<Cache>, String> {
    if room(total).is_none() {
        return Ok(None);
    }
    let path = PathBuf::from(format!("/dev/shm/adamite-image-{}", process::id()));
    DirBuilder::new()
        .mode(0o700)
        .create(&path)
        .map_err(|e| format!("Couldn't prepare space for the download: {e}"))?;
    let cache = Cache(path);
    let error = |e| format!("Couldn't download Adamite: {e}");
    let mut log = OpenOptions::new().append(true).open(LOG).map_err(error)?;
    writeln!(log, "\n> skopeo copy {source}").map_err(error)?;
    let mut child = Command::new("skopeo")
        .args([
            "--command-timeout",
            "2h",
            "copy",
            "--preserve-digests",
            source,
            &cache.reference(),
        ])
        .stdin(Stdio::null())
        .stdout(log.try_clone().map_err(error)?)
        .stderr(log)
        .spawn()
        .map_err(error)?;
    let start = Instant::now();
    let mut last = 0;
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(Some(_)) => return Err("Adamite couldn't be downloaded. Check the connection or install from this USB stick.".into()),
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(error(e));
            }
            Ok(None) => {}
        }
        if let Some(done) = received(&cache.0)
            && done >= last
            && done < total
        {
            last = done;
            let seconds = start.elapsed().as_secs_f64();
            report(Download {
                done,
                total,
                bytes_per_second: (seconds >= 1.0).then(|| (done as f64 / seconds) as u64),
            });
        }
        thread::sleep(Duration::from_millis(250));
    }
    // Only skopeo's success confirms the whole image, including its digest.
    report(Download {
        done: total,
        total,
        bytes_per_second: None,
    });
    report(Download {
        done: 0,
        total: 0,
        bytes_per_second: None,
    });
    Ok(Some(cache))
}

fn received(directory: &Path) -> Option<u64> {
    // The OCI writer renames oci-put-blob* into blobs/sha256 as each layer
    // finishes. Count completed files first to avoid counting a rename twice.
    let mut bytes = 0u64;
    for (dir, prefix) in [
        (directory.join("blobs/sha256"), ""),
        (directory.into(), "oci-put-blob"),
    ] {
        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => return None,
        };
        for entry in entries {
            let entry = entry.ok()?;
            if entry
                .file_name()
                .as_encoded_bytes()
                .starts_with(prefix.as_bytes())
            {
                bytes = bytes.checked_add(entry.metadata().ok()?.len())?;
            }
        }
    }
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_partial_and_finished_blobs_and_cleans_up() {
        let dir = std::env::temp_dir().join(format!("adamite-progress-{}", process::id()));
        fs::create_dir(&dir).unwrap();
        let cache = Cache(dir.clone());
        let partial = dir.join("oci-put-blob123");
        fs::write(dir.join("index.json"), "ignored").unwrap();
        fs::write(&partial, b"1234").unwrap();
        assert_eq!(received(&dir), Some(4));
        fs::create_dir_all(dir.join("blobs/sha256")).unwrap();
        fs::rename(partial, dir.join("blobs/sha256/first")).unwrap();
        fs::write(dir.join("oci-put-blob456"), b"56").unwrap();
        assert_eq!(received(&dir), Some(6));
        drop(cache);
        assert!(!dir.exists());
    }
}
