//! Verification and staging for native Circuit editor processes.
//!
//! The caller must obtain explicit user consent before executing native code.
//! Receipt keys are project data and do not establish publisher identity.

use std::io::Read;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use base64::Engine;
use serde::{Deserialize, Serialize};

use crate::{install, lock::Lock, manifest, package};

const RECEIPT_DIR: &str = ".kit-native";

fn read_limited(path: &Path, limit: u64) -> Result<Vec<u8>> {
    let file = std::fs::File::open(path)?;
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= limit, "{} exceeds the size limit", path.display());
    Ok(bytes)
}

#[derive(Serialize, Deserialize)]
struct Receipt {
    release: package::ReleaseManifest,
    keys: Vec<package::PublisherKey>,
}

/// Save the signed package used to install a native Circuit. Called only on
/// the freshly extracted staging directory before the installation is swapped.
pub(crate) fn write_receipt(
    fresh: &Path,
    release: &package::ReleaseManifest,
    keys: &[package::PublisherKey],
    bytes: &[u8],
) -> Result<()> {
    let dir = fresh.join(RECEIPT_DIR);
    ensure!(!dir.exists(), "package contains the reserved native receipt directory");
    std::fs::create_dir(&dir)?;
    let receipt = Receipt { release: release.clone(), keys: keys.to_vec() };
    std::fs::write(dir.join("receipt.json"), serde_json::to_vec(&receipt)?)?;
    std::fs::write(dir.join("package.kitcircuit"), bytes)?;
    Ok(())
}

/// Verified native code extracted from the signed package into a private
/// temporary directory. Keep this value alive until the helper process exits.
pub struct Prepared {
    _directory: tempfile::TempDir,
    pub library: PathBuf,
    pub id: String,
    pub version: String,
    pub package_sha256: String,
    /// Publisher key ID is informational; the project does not authenticate it.
    pub key_id: String,
    pub publisher_key_sha256: String,
}

/// Verify an enabled installed Circuit and stage its signed native library.
/// The receipt's publisher keys are not trusted identities: callers must
/// explicitly warn the user and obtain consent before executing the library.
pub fn prepare(project: &Path, id: &str) -> Result<Prepared> {
    manifest::validate_id(id)?;
    let platform = manifest::host_platform();
    ensure!(["linux", "macos", "windows"].contains(&platform), "native Circuits require a desktop platform");
    let lock = Lock::load(project)?;
    let locked = lock.get(id).context("Circuit is not installed")?;
    ensure!(locked.enabled, "Circuit is disabled");
    let installed = install::circuit_dir(project, id);
    let current = manifest::Manifest::load(&installed)?;
    ensure!(
        current.circuit.id == id && current.circuit.version == locked.version,
        "installed Circuit does not match the lockfile"
    );
    ensure!(current.circuit.permissions.iter().any(|p| p == "native"), "native permission was not declared");
    ensure!(current.circuit.permissions.iter().any(|p| p == "editor.ui"), "editor.ui permission was not declared");
    if let Some(reason) = current.incompatibility(&manifest::kit_version(), platform) {
        bail!("Circuit is incompatible: {reason}");
    }

    let architecture = std::env::consts::ARCH;
    ensure!(current.circuit.architectures.iter().any(|a| a == architecture), "Circuit does not support {architecture}");
    let target = format!("{platform}-{architecture}");
    let entry = current.entry.native.get(&target).with_context(|| format!("no native editor for {target}"))?;

    for (dependency, requirement) in &current.dependencies {
        let dep = lock.get(dependency).with_context(|| format!("missing dependency {dependency}"))?;
        ensure!(dep.enabled, "dependency {dependency} is disabled");
        let version = semver::Version::parse(&dep.version)?;
        ensure!(
            semver::VersionReq::parse(requirement)?.matches(&version),
            "dependency {dependency} has incompatible version"
        );
        let installed_dep = manifest::Manifest::load(&install::circuit_dir(project, dependency))?;
        ensure!(
            installed_dep.circuit.id == *dependency && installed_dep.circuit.version == dep.version,
            "dependency {dependency} does not match the lockfile"
        );
    }

    let dir = installed.join(RECEIPT_DIR);
    let receipt_path = dir.join("receipt.json");
    let receipt: Receipt =
        serde_json::from_slice(&read_limited(&receipt_path, 1024 * 1024).context("reading native receipt")?)?;
    ensure!(receipt.release.manifest == current, "installed manifest differs from the signed release");
    ensure!(
        receipt.release.package.sha256.eq_ignore_ascii_case(&locked.sha256),
        "signed package differs from the lockfile"
    );
    let package_path = dir.join("package.kitcircuit");
    let bytes = read_limited(&package_path, package::MAX_PACKAGE_BYTES)?;
    package::verify(&bytes, &receipt.release, &receipt.keys)?;
    let key = match &receipt.release.package.key_id {
        Some(id) => receipt.keys.iter().find(|key| &key.key_id == id).context("publisher key is missing")?,
        None => receipt.keys.first().context("publisher key is missing")?,
    };
    let key_bytes = base64::engine::general_purpose::STANDARD.decode(&key.public_key)?;

    let directory = tempfile::Builder::new().prefix("kit-native-").tempdir()?;
    let extracted = directory.path().join("package");
    let archived = package::extract(&bytes, &extracted)?;
    ensure!(archived == current, "signed package manifest does not match the installed Circuit");
    let library = extracted.join(entry);
    ensure!(library.is_file(), "native editor library is missing from the package");
    Ok(Prepared {
        _directory: directory,
        library,
        id: id.to_owned(),
        version: locked.version.clone(),
        package_sha256: locked.sha256.clone(),
        key_id: receipt.release.package.key_id.clone().unwrap_or_else(|| "(unspecified)".into()),
        publisher_key_sha256: package::sha256_hex(&key_bytes),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stages_only_verified_enabled_native_packages() {
        let src = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        let platform = manifest::host_platform();
        let architecture = std::env::consts::ARCH;
        std::fs::write(
            src.path().join("circuit.toml"),
            format!(
                "schema = 1\n[circuit]\nid = \"kit.test\"\nname = \"Test\"\npublisher = \"kit\"\ndescription = \"Test\"\nversion = \"1.0.0\"\nlicense = \"MIT\"\nkit = \">=0.0.1\"\nplatforms = [\"{platform}\"]\narchitectures = [\"{architecture}\"]\npermissions = [\"native\", \"editor.ui\"]\n[entry.native]\n\"{platform}-{architecture}\" = \"editor.so\"\n"
            ),
        )
        .unwrap();
        std::fs::write(src.path().join("editor.so"), b"signed library").unwrap();
        let (manifest, bytes) = package::pack(src.path()).unwrap();
        let key = ed25519_dalek::SigningKey::from_bytes(&[7; 32]);
        let keys = vec![package::PublisherKey {
            key_id: "key".into(),
            public_key: base64::engine::general_purpose::STANDARD.encode(key.verifying_key().to_bytes()),
        }];
        let release = package::release_manifest(&manifest, &bytes, None, Some(("key", &key)));
        install::install(project.path(), &release, &bytes, &keys, "test").unwrap();
        std::fs::write(install::circuit_dir(project.path(), "kit.test").join("editor.so"), b"modified").unwrap();
        let staged = prepare(project.path(), "kit.test").unwrap();
        assert_eq!(std::fs::read(&staged.library).unwrap(), b"signed library");
        install::set_enabled(project.path(), "kit.test", false).unwrap();
        assert!(prepare(project.path(), "kit.test").is_err());
        install::set_enabled(project.path(), "kit.test", true).unwrap();
        std::fs::write(
            install::circuit_dir(project.path(), "kit.test").join(RECEIPT_DIR).join("package.kitcircuit"),
            b"modified",
        )
        .unwrap();
        assert!(prepare(project.path(), "kit.test").is_err());
        assert!(prepare(project.path(), "../evil").is_err());
    }
}
