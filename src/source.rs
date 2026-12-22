//! Checks the installation source while the target disk is still untouched.

use crate::install::{DOWNLOAD, PACK, PACKED, Source, command};
use crate::progress::{self, Download};
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

pub(crate) const ISO_IMAGE: &str = "/run/install/repo/adamite";

pub(crate) fn can_pack() -> bool {
    Path::new(PACK).is_file() && Path::new("/run/rootfsbase/usr").is_dir()
}

/// Keep the temporary image alive until bootc has finished reading it.
pub struct Prepared {
    pub reference: String,
    _cache: Option<progress::Cache>,
}

/// The update reference is set separately, so it stays on the latest release.
pub fn prepare(source: Source, report: &mut impl FnMut(Download)) -> Result<Prepared, String> {
    match source {
        Source::Download => {
            let (mut reference, total) = download()?;
            let cache = progress::stage(&reference, total, report)?;
            if let Some(cache) = &cache {
                reference = cache.reference();
            }
            Ok(Prepared {
                reference,
                _cache: cache,
            })
        }
        Source::ThisStick => prepare_stick()
            .map(|reference| Prepared {
                reference,
                _cache: None,
            })
            .map_err(|details| format!("{details} Try downloading instead.")),
    }
}

pub(crate) fn prepare_stick() -> Result<String, String> {
    let prepare = || {
        let reference = if can_pack() {
            command(PACK, &[], None)?;
            PACKED.to_owned()
        } else {
            format!("oci:{ISO_IMAGE}:adamite")
        };
        let (directory, tag) = reference
            .strip_prefix("oci:")
            .and_then(|reference| reference.rsplit_once(':'))
            .ok_or("Invalid packed image reference.")?;
        check_layout(Path::new(directory), tag)?;
        Ok::<_, String>(reference)
    };
    prepare()
        .map_err(|details| format!("Adamite couldn't be prepared from this USB stick. ({details})"))
}

fn download() -> Result<(String, u64), String> {
    let out = Command::new("skopeo")
        .args([
            "--command-timeout",
            "25s",
            "--override-os",
            "linux",
            "--override-arch",
            "amd64",
            "inspect",
            "--no-tags",
            "--format",
            "{{.Os}} {{.Architecture}} {{.Digest}} {{range .LayersData}}{{.Size}} {{end}}",
            DOWNLOAD,
        ])
        .output()
        .map_err(|e| format!("Adamite's download couldn't be checked. (skopeo: {e})"))?;
    if !out.status.success() {
        return Err(
            "Adamite couldn't be reached. Check the internet connection and try again.".into(),
        );
    }
    pin_download(&String::from_utf8_lossy(&out.stdout))
}

fn pin_download(result: &str) -> Result<(String, u64), String> {
    let mut fields = result.split_ascii_whitespace();
    let (Some("linux"), Some("amd64"), Some(digest)) =
        (fields.next(), fields.next(), fields.next())
    else {
        return Err("The download didn't contain a Linux image for this device.".into());
    };
    sha256_hex(digest).ok_or("The download returned an invalid image digest.")?;
    let (repository, _) = DOWNLOAD
        .rsplit_once(':')
        .ok_or("Invalid download image reference.")?;
    // For a multi-platform image skopeo returns the index digest, after checking the selected image.
    let total = fields
        .try_fold(0u64, |sum, size| sum.checked_add(size.parse().ok()?))
        .filter(|size| *size > 0)
        .ok_or("Adamite's download has an invalid size.")?;
    Ok((format!("{repository}@{digest}"), total))
}

const MANIFEST: &str = "application/vnd.oci.image.manifest.v1+json";
const CONFIG: &str = "application/vnd.oci.image.config.v1+json";
const LAYER: &str = "application/vnd.oci.image.layer.v1.tar+zstd";
const REF_NAME: &str = "org.opencontainers.image.ref.name";

fn check_layout(directory: &Path, tag: &str) -> Result<(), String> {
    let layout = json(&directory.join("oci-layout"))?;
    if layout["imageLayoutVersion"].as_str() != Some("1.0.0") {
        return Err("Unsupported OCI layout version.".into());
    }
    let index = json(&directory.join("index.json"))?;
    if index["schemaVersion"].as_u64() != Some(2) {
        return Err("Invalid OCI index version.".into());
    }
    let entries = index["manifests"]
        .as_array()
        .ok_or("Missing OCI manifests.")?;
    let mut matching = entries
        .iter()
        .filter(|entry| entry["annotations"][REF_NAME].as_str() == Some(tag));
    let entry = matching
        .next()
        .ok_or("Adamite is missing from the OCI index.")?;
    if matching.next().is_some() || entry["mediaType"].as_str() != Some(MANIFEST) {
        return Err("Invalid Adamite entry in the OCI index.".into());
    }

    let manifest = json(&blob(directory, entry)?)?;
    if manifest["schemaVersion"].as_u64() != Some(2)
        || manifest
            .get("mediaType")
            .is_some_and(|value| value != MANIFEST)
        || manifest["config"]["mediaType"].as_str() != Some(CONFIG)
    {
        return Err("Invalid OCI image manifest.".into());
    }
    let layers = manifest["layers"]
        .as_array()
        .filter(|layers| !layers.is_empty())
        .ok_or("The OCI image has no layers.")?;
    let config = json(&blob(directory, &manifest["config"])?)?;
    if config["os"].as_str() != Some("linux") || config["architecture"].as_str() != Some("amd64") {
        return Err("The USB stick didn't contain a Linux image for this device.".into());
    }
    let rootfs = &config["rootfs"];
    let diff_ids = rootfs["diff_ids"].as_array();
    if rootfs["type"].as_str() != Some("layers")
        || !diff_ids.is_some_and(|ids| {
            ids.len() == layers.len()
                && ids
                    .iter()
                    .all(|id| id.as_str().and_then(sha256_hex).is_some())
        })
    {
        return Err("Invalid OCI root filesystem configuration.".into());
    }
    for layer in layers {
        if !matches!(
            layer["mediaType"].as_str(),
            Some(LAYER | "application/vnd.oci.image.layer.v1.tar+gzip")
        ) {
            return Err("Invalid OCI layer type.".into());
        }
        blob(directory, layer)?;
    }
    Ok(())
}

fn sha256_hex(digest: &str) -> Option<&str> {
    let hex = digest.strip_prefix("sha256:")?;
    (hex.len() == 64 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))).then_some(hex)
}

fn blob(directory: &Path, descriptor: &Value) -> Result<PathBuf, String> {
    let hex = descriptor["digest"]
        .as_str()
        .and_then(sha256_hex)
        .ok_or("Invalid OCI blob digest.")?;
    let size = descriptor["size"]
        .as_u64()
        .ok_or("Invalid OCI blob size.")?;
    let path = directory.join("blobs").join("sha256").join(hex);
    let metadata = fs::symlink_metadata(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    if !metadata.is_file() || metadata.len() != size {
        return Err(format!(
            "OCI blob sha256:{hex} is missing or has the wrong size."
        ));
    }
    if checksum(&path)? != hex {
        return Err(format!("OCI blob sha256:{hex} failed its checksum."));
    }
    Ok(path)
}

// Keep even a multi-gigabyte layer out of the installer's heap.
fn checksum(path: &Path) -> Result<String, String> {
    let out = Command::new("sha256sum")
        .arg(path)
        .output()
        .map_err(|e| format!("sha256sum: {e}"))?;
    if !out.status.success() {
        return Err(format!("Couldn't check {}.", path.display()));
    }
    Ok(String::from_utf8_lossy(&out.stdout)
        .split_ascii_whitespace()
        .next()
        .unwrap_or_default()
        .to_owned())
}

fn json(path: &Path) -> Result<Value, String> {
    let error = |e| format!("{}: {e}", path.display());
    let metadata = fs::symlink_metadata(path).map_err(error)?;
    // The packer's metadata is small. Do not read a layer into memory as JSON.
    if !metadata.is_file() || metadata.len() > 4 * 1024 * 1024 {
        return Err(format!("{}: invalid OCI metadata file", path.display()));
    }
    let data = fs::read(path).map_err(error)?;
    serde_json::from_slice(&data).map_err(|e| format!("{}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn checks_platform_and_pins_only_a_valid_digest() {
        let digest = format!("sha256:{}", "a".repeat(64));
        assert_eq!(
            pin_download(&format!("linux amd64 {digest} 20 30\n")),
            Ok((format!("docker://ghcr.io/adamitelinux/adamite@{digest}"), 50))
        );
        for bad in [
            "".into(),
            format!("linux arm64 {digest} 10"),
            format!("windows amd64 {digest} 10"),
            format!("linux amd64 {digest}"),
            format!("linux amd64 {digest} {} 1", u64::MAX),
            format!("linux amd64 {digest} extra"),
            format!("linux amd64 sha256:{}", "A".repeat(64)),
            "linux amd64 sha256:../manifest".into(),
        ] {
            assert!(pin_download(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn checks_packed_metadata_and_referenced_blobs() {
        let directory = std::env::temp_dir().join(format!("adamite-source-{}", std::process::id()));
        let blobs = directory.join("blobs/sha256");
        fs::create_dir_all(&blobs).unwrap();
        let write_blob = |data: &[u8], media_type: &str| {
            let tmp = directory.join("blob");
            fs::write(&tmp, data).unwrap();
            let hex = checksum(&tmp).unwrap();
            fs::rename(tmp, blobs.join(&hex)).unwrap();
            json!({"digest": format!("sha256:{hex}"), "size": data.len(), "mediaType": media_type})
        };
        let config = json!({
            "os": "linux",
            "architecture": "amd64",
            "rootfs": {"type": "layers", "diff_ids": [format!("sha256:{}", "1".repeat(64))]}
        });
        let layer = write_blob(b"layer", LAYER);
        let layer_path = blob(&directory, &layer).unwrap();
        let config = write_blob(config.to_string().as_bytes(), CONFIG);
        let manifest = json!({
            "schemaVersion": 2, "mediaType": MANIFEST, "config": config, "layers": [layer]
        });
        let mut entry = write_blob(manifest.to_string().as_bytes(), MANIFEST);
        entry["annotations"] = json!({(REF_NAME): "adamite"});
        let index = json!({"schemaVersion": 2, "manifests": [entry]});
        fs::write(directory.join("index.json"), index.to_string()).unwrap();
        assert!(check_layout(&directory, "adamite").is_err());

        fs::write(
            directory.join("oci-layout"),
            r#"{"imageLayoutVersion":"1.0.0"}"#,
        )
        .unwrap();
        assert!(check_layout(&directory, "adamite").is_ok());
        assert!(check_layout(&directory, "other-tag").is_err());

        // Older installer ISOs have gzip layers and omit the optional manifest mediaType.
        let mut legacy = manifest;
        legacy.as_object_mut().unwrap().remove("mediaType");
        legacy["layers"][0]["mediaType"] = json!("application/vnd.oci.image.layer.v1.tar+gzip");
        let mut entry = write_blob(legacy.to_string().as_bytes(), MANIFEST);
        entry["annotations"] = json!({(REF_NAME): "adamite"});
        let legacy_index = json!({"schemaVersion": 2, "manifests": [entry]});
        fs::write(directory.join("index.json"), legacy_index.to_string()).unwrap();
        assert!(check_layout(&directory, "adamite").is_ok());

        fs::write(&layer_path, b"other").unwrap();
        assert!(
            check_layout(&directory, "adamite")
                .unwrap_err()
                .contains("checksum")
        );
        fs::write(&layer_path, b"bad").unwrap();
        assert!(
            check_layout(&directory, "adamite")
                .unwrap_err()
                .contains("wrong size")
        );
        fs::remove_file(&layer_path).unwrap();
        assert!(check_layout(&directory, "adamite").is_err());

        let mut malformed = index;
        malformed["manifests"][0]["digest"] = json!("sha256:../../wrong");
        fs::write(directory.join("index.json"), malformed.to_string()).unwrap();
        assert_eq!(
            check_layout(&directory, "adamite"),
            Err("Invalid OCI blob digest.".into())
        );
        fs::remove_dir_all(directory).unwrap();
    }
}
