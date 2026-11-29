//! Platform Hook packages and per-user installs, for the Hook Manager Circuit.
//!
//! A Hook package is a deterministic gzip'd tar (`<id>-<version>.kithook`)
//! with `hook.toml` at its root, published with a `hook.json` release
//! manifest, exactly like Circuits. Hooks are installed per user (never inside
//! a project, so opening someone's project can't run code) into
//! `<root>/<id>/`, where `root` is the Kit settings folder's `hook/`.
//!
//! Installs are atomic: the package is verified (size, SHA-256, publisher
//! signature), unpacked into a hidden staging folder, checked again, then
//! swapped in. A Hook that ships an exporter program must be signed, and only
//! that declared program is made executable. Nothing in the package is run
//! during installation.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use base64::Engine;
use kit_hook_sdk::{HookManifest, MANIFEST_FILE};
use semver::{Version, VersionReq};
use serde::{Deserialize, Serialize};

use crate::package::{PackageInfo, PublisherKey, check_relative, check_signature, package_files, sha256_hex, unpack};

/// Package file extension.
pub const EXTENSION: &str = "kithook";
/// Install receipt kept next to an installed Hook's `hook.toml`.
pub const RECEIPT: &str = ".kit-hook.json";

/// `hook.json`: what the registry publishes for each Hook release.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HookReleaseManifest {
    pub manifest: HookManifest,
    pub package: PackageInfo,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    /// The Hook's settings form (its `config_schema` file, parsed), so the
    /// Circuit API can describe and validate settings without the package.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_schema: Option<kit_hook_sdk::schema::ConfigSchema>,
}

/// Written at install time; marks a Hook as managed by the Hook Manager.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Receipt {
    pub id: String,
    pub version: String,
    pub sha256: String,
    pub source: String,
    pub installed_at: u64,
}

#[derive(Clone, Debug)]
pub struct InstalledHook {
    pub dir: PathBuf,
    pub manifest: HookManifest,
    /// `None` for a Hook someone copied in by hand.
    pub receipt: Option<Receipt>,
}

/// Where the Hook Manager installs Hooks for this user: the Kit settings
/// folder's `hook/` (the same folder the editor keeps its settings in).
pub fn user_root() -> Option<PathBuf> {
    let settings = if cfg!(windows) {
        std::env::var_os("APPDATA").map(|p| PathBuf::from(p).join("Kit"))
    } else if cfg!(target_os = "macos") {
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/Application Support/Kit"))
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
            .map(|p| p.join("kit"))
    };
    settings.map(|s| s.join("hook"))
}

pub fn file_name(id: &str, version: &str) -> String {
    format!("{id}-{version}.{EXTENSION}")
}

/// The bytes a publisher signs. Distinct from Circuits' message, so a Circuit
/// signature can never vouch for a Hook package.
pub fn signed_message(id: &str, version: &str, sha256: &str) -> Vec<u8> {
    format!("kit-hook/v1\n{id}\n{version}\n{sha256}\n").into_bytes()
}

/// Is `path` (inside the Hook) one of the programs `[export]` may run?
fn is_program(manifest: &HookManifest, path: &str) -> bool {
    let Some(export) = &manifest.export else { return false };
    if !export.command.contains("{target}") {
        return path == export.command || path == format!("{}.exe", export.command);
    }
    let (before, after) = export.command.split_once("{target}").unwrap();
    path.strip_prefix(before)
        .and_then(|rest| rest.strip_suffix(after).or_else(|| rest.strip_suffix(&format!("{after}.exe"))))
        .is_some_and(|target| !target.is_empty() && !target.contains('/'))
}

/// Pack a Hook source folder (with `hook.toml` at its root).
pub fn pack(dir: &Path) -> Result<(HookManifest, Vec<u8>)> {
    let manifest = HookManifest::load(dir).map_err(|e| anyhow::anyhow!("{e}"))?;
    manifest.validate_package().map_err(|e| anyhow::anyhow!("{e}"))?;
    let files = package_files(dir)?;
    let names: Vec<String> = files.iter().map(|p| p.to_string_lossy().replace('\\', "/")).collect();
    if let Some(export) = &manifest.export {
        ensure!(
            names.iter().any(|n| is_program(&manifest, n)),
            "[export] command {} has no program in the package (build it first)",
            export.command
        );
    }
    if let Some(schema) = &manifest.config_schema {
        ensure!(names.iter().any(|n| n == schema), "config_schema {schema} is missing");
        let text = std::fs::read_to_string(dir.join(schema))?;
        kit_hook_sdk::schema::ConfigSchema::parse(&text).map_err(|e| anyhow::anyhow!("{e}"))?;
    }
    let gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
    let mut tar = tar::Builder::new(gz);
    tar.mode(tar::HeaderMode::Deterministic);
    for (rel, name) in files.iter().zip(&names) {
        check_relative(name)?;
        let data = std::fs::read(dir.join(rel))?;
        let mut header = tar::Header::new_gnu();
        header.set_size(data.len() as u64);
        header.set_mode(if is_program(&manifest, name) { 0o755 } else { 0o644 });
        header.set_mtime(0);
        header.set_cksum();
        tar.append_data(&mut header, name, data.as_slice())?;
    }
    Ok((manifest, tar.into_inner()?.finish()?))
}

/// Build `hook.json` for packed bytes, optionally signing them.
pub fn release_manifest(
    dir: &Path,
    manifest: &HookManifest,
    bytes: &[u8],
    signer: Option<(&str, &ed25519_dalek::SigningKey)>,
) -> HookReleaseManifest {
    let sha256 = sha256_hex(bytes);
    let (signature, key_id) = match signer {
        Some((key_id, key)) => {
            use ed25519_dalek::Signer;
            let sig = key.sign(&signed_message(&manifest.id, &manifest.version, &sha256));
            (Some(base64::engine::general_purpose::STANDARD.encode(sig.to_bytes())), Some(key_id.to_owned()))
        }
        None => (None, None),
    };
    HookReleaseManifest {
        manifest: manifest.clone(),
        package: PackageInfo {
            file: file_name(&manifest.id, &manifest.version),
            sha256,
            size: bytes.len() as u64,
            signature,
            key_id,
        },
        notes: std::fs::read_to_string(dir.join("NOTES.md")).ok(),
        config_schema: manifest
            .config_schema
            .as_ref()
            .and_then(|p| std::fs::read_to_string(dir.join(p)).ok())
            .and_then(|text| kit_hook_sdk::schema::ConfigSchema::parse(&text).ok()),
    }
}

/// Check downloaded bytes against the release. Hooks with an exporter run
/// code, so they must carry a valid publisher signature.
pub fn verify(bytes: &[u8], release: &HookReleaseManifest, keys: &[PublisherKey]) -> Result<()> {
    let p = &release.package;
    ensure!(bytes.len() as u64 == p.size, "the download is {} bytes but the release says {}", bytes.len(), p.size);
    let actual = sha256_hex(bytes);
    ensure!(
        actual == p.sha256.to_ascii_lowercase(),
        "checksum mismatch: expected {}, got {actual}. The download is damaged or was changed.",
        p.sha256
    );
    if release.manifest.export.is_some() {
        ensure!(p.signature.is_some(), "Hooks with an exporter must be signed by their publisher");
        ensure!(!keys.is_empty(), "the registry has no signing key for this Hook's publisher");
    }
    let m = &release.manifest;
    check_signature(&signed_message(&m.id, &m.version, &actual), p, keys)
}

/// Why this Hook can't be installed here, if it can't.
pub fn incompatibility(m: &HookManifest, kit: &Version, hook_manager: Option<&Version>) -> Option<String> {
    match VersionReq::parse(&m.kit) {
        Ok(req) if !req.matches(kit) => return Some(format!("needs Kit {} (this is {kit})", m.kit)),
        Err(_) => return Some(format!("has an unreadable Kit requirement `{}`", m.kit)),
        _ => {}
    }
    if !m.hook_manager.is_empty() {
        let req = VersionReq::parse(&m.hook_manager).ok();
        match (req, hook_manager) {
            (Some(req), Some(v)) if !req.matches(v) => {
                return Some(format!("needs Hook Manager {} (installed: {v})", m.hook_manager));
            }
            (None, _) => return Some(format!("has an unreadable Hook Manager requirement `{}`", m.hook_manager)),
            _ => {}
        }
    }
    let os = crate::manifest::host_platform();
    if !m.platforms.iter().any(|p| p == os) {
        return Some(format!("doesn't run on {os} (supports {})", m.platforms.join(", ")));
    }
    let arch = std::env::consts::ARCH;
    if !m.architectures.is_empty() && !m.architectures.iter().any(|a| a == arch) {
        return Some(format!("doesn't run on {arch} (supports {})", m.architectures.join(", ")));
    }
    None
}

fn read_receipt(dir: &Path) -> Option<Receipt> {
    serde_json::from_str(&std::fs::read_to_string(dir.join(RECEIPT)).ok()?).ok()
}

/// Hooks installed under `root`, sorted by id. Hidden (staging) folders and
/// folders whose name doesn't match their Hook id are skipped.
pub fn installed(root: &Path) -> Vec<InstalledHook> {
    let Ok(entries) = std::fs::read_dir(root) else { return Vec::new() };
    let mut out: Vec<InstalledHook> = entries
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
        .filter_map(|e| {
            let dir = e.path();
            let manifest = HookManifest::load(&dir).ok()?;
            (manifest.id == e.file_name().to_string_lossy()).then(|| InstalledHook {
                receipt: read_receipt(&dir),
                dir,
                manifest,
            })
        })
        .collect();
    out.sort_by(|a, b| a.manifest.id.cmp(&b.manifest.id));
    out
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

#[cfg(unix)]
fn make_executable(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))?;
    Ok(())
}

#[cfg(not(unix))]
fn make_executable(_: &Path) -> Result<()> {
    Ok(())
}

/// Verify and install (or update) a Hook under `root`.
pub fn install(
    root: &Path,
    release: &HookReleaseManifest,
    bytes: &[u8],
    keys: &[PublisherKey],
    source: &str,
    kit: &Version,
    hook_manager: Option<&Version>,
) -> Result<()> {
    verify(bytes, release, keys)?;
    let m = &release.manifest;
    m.validate_package().map_err(|e| anyhow::anyhow!("{e}"))?;
    if let Some(why) = incompatibility(m, kit, hook_manager) {
        bail!("{} {} {why}", m.name, m.version);
    }
    std::fs::create_dir_all(root).with_context(|| format!("creating {}", root.display()))?;
    let dest = root.join(&m.id);
    let staging = root.join(format!(".{}.partial", m.id));
    let old = root.join(format!(".{}.old", m.id));
    for leftover in [&staging, &old] {
        if leftover.exists() {
            std::fs::remove_dir_all(leftover)?;
        }
    }
    let result = (|| -> Result<()> {
        unpack(bytes, &staging)?;
        let inside = HookManifest::load(&staging).map_err(|e| anyhow::anyhow!("{e}"))?;
        ensure!(
            inside.id == m.id && inside.version == m.version,
            "the package contains {} {}, not {} {}",
            inside.id,
            inside.version,
            m.id,
            m.version
        );
        ensure!(inside == *m, "the package's hook.toml doesn't match its release manifest");
        // Only the declared exporter becomes executable.
        if let Some(export) = &m.export {
            let program = staging.join(export.program_for(&kit_hook_sdk::host_target()));
            let meta = std::fs::symlink_metadata(&program)
                .with_context(|| format!("{} has no exporter for this computer", m.name))?;
            ensure!(meta.is_file(), "the exporter is not a regular file");
            make_executable(&program)?;
        }
        let receipt = Receipt {
            id: m.id.clone(),
            version: m.version.clone(),
            sha256: release.package.sha256.clone(),
            source: source.to_owned(),
            installed_at: now(),
        };
        std::fs::write(staging.join(RECEIPT), serde_json::to_vec_pretty(&receipt)?)?;
        Ok(())
    })();
    if let Err(e) = result {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(e);
    }
    if dest.exists() {
        std::fs::rename(&dest, &old).with_context(|| format!("replacing {}", dest.display()))?;
    }
    if let Err(e) = std::fs::rename(&staging, &dest) {
        if old.exists() {
            let _ = std::fs::rename(&old, &dest);
        }
        let _ = std::fs::remove_dir_all(&staging);
        return Err(e).with_context(|| format!("installing into {}", dest.display()));
    }
    if old.exists() {
        let _ = std::fs::remove_dir_all(&old);
    }
    Ok(())
}

/// Remove a Hook the Hook Manager installed. Hooks copied in by hand (no
/// receipt) are left for the developer to remove. Project settings for the
/// Hook are never touched.
pub fn uninstall(root: &Path, id: &str) -> Result<()> {
    check_relative(id)?;
    ensure!(!id.contains('/'), "not a Hook id: {id}");
    let dir = root.join(id);
    ensure!(dir.join(MANIFEST_FILE).is_file(), "{id} is not installed");
    ensure!(
        read_receipt(&dir).is_some(),
        "{id} was installed by hand; remove {} yourself",
        dir.display()
    );
    let trash = root.join(format!(".{id}.removing"));
    if trash.exists() {
        std::fs::remove_dir_all(&trash)?;
    }
    std::fs::rename(&dir, &trash)?;
    std::fs::remove_dir_all(&trash)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source(dir: &Path, with_exporter: bool) {
        let mut text = String::from(
            "schema = 1\nid = \"demo\"\nname = \"Demo\"\ngroup = \"desktop\"\naccess = \"request\"\n\
             version = \"0.2.0\"\nkit = \">=0.1.0\"\nplatforms = [\"linux\", \"windows\", \"macos\"]\n\
             config_schema = \"schemas/config.toml\"\n",
        );
        if with_exporter {
            text.push_str("permissions = [\"process.spawn\"]\n[export]\ncommand = \"bin/{target}/demo\"\nprotocol = 1\n");
            let bin = dir.join("bin").join(kit_hook_sdk::host_target());
            std::fs::create_dir_all(&bin).unwrap();
            let name = if cfg!(windows) { "demo.exe" } else { "demo" };
            std::fs::write(bin.join(name), b"#!/bin/sh\necho hi\n").unwrap();
        }
        std::fs::create_dir_all(dir.join("schemas")).unwrap();
        std::fs::write(dir.join("schemas/config.toml"), "[[section]]\nid = \"app\"\ntitle = \"App\"\n").unwrap();
        std::fs::write(dir.join("hook.toml"), text).unwrap();
        std::fs::write(dir.join("NOTES.md"), "First.\n").unwrap();
    }

    fn key() -> (ed25519_dalek::SigningKey, Vec<PublisherKey>) {
        let key = ed25519_dalek::SigningKey::from_bytes(&[3; 32]);
        let pk = base64::engine::general_purpose::STANDARD.encode(key.verifying_key().to_bytes());
        (key, vec![PublisherKey { key_id: "kit-1".into(), public_key: pk }])
    }

    #[test]
    fn packs_reproducibly_and_installs_and_uninstalls() {
        let src = tempfile::tempdir().unwrap();
        source(src.path(), true);
        let (m, a) = pack(src.path()).unwrap();
        assert_eq!(a, pack(src.path()).unwrap().1, "same source, same bytes");
        let (k, keys) = key();
        let rel = release_manifest(src.path(), &m, &a, Some(("kit-1", &k)));
        assert_eq!(rel.notes.as_deref(), Some("First.\n"));
        assert_eq!(rel.config_schema.as_ref().unwrap().sections[0].id, "app");

        let root = tempfile::tempdir().unwrap();
        let kit = Version::new(0, 1, 4);
        install(root.path(), &rel, &a, &keys, "test", &kit, None).unwrap();
        let list = installed(root.path());
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].receipt.as_ref().unwrap().version, "0.2.0");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let program = list[0].dir.join(m.export.as_ref().unwrap().program_for(&kit_hook_sdk::host_target()));
            assert_eq!(std::fs::metadata(program).unwrap().permissions().mode() & 0o111, 0o111);
            let schema = std::fs::metadata(list[0].dir.join("schemas/config.toml")).unwrap();
            assert_eq!(schema.permissions().mode() & 0o111, 0, "data files stay non-executable");
        }
        // Reinstalling (an update) swaps atomically.
        install(root.path(), &rel, &a, &keys, "test", &kit, None).unwrap();
        assert_eq!(installed(root.path()).len(), 1);
        uninstall(root.path(), "demo").unwrap();
        assert!(installed(root.path()).is_empty());
        assert!(std::fs::read_dir(root.path()).unwrap().next().is_none(), "no leftovers");
    }

    #[test]
    fn exporters_must_be_signed_and_tampering_is_rejected() {
        let src = tempfile::tempdir().unwrap();
        source(src.path(), true);
        let (m, bytes) = pack(src.path()).unwrap();
        let (k, keys) = key();
        let unsigned = release_manifest(src.path(), &m, &bytes, None);
        assert!(verify(&bytes, &unsigned, &keys).unwrap_err().to_string().contains("signed"));
        let other = ed25519_dalek::SigningKey::from_bytes(&[4; 32]);
        let forged = release_manifest(src.path(), &m, &bytes, Some(("kit-1", &other)));
        assert!(verify(&bytes, &forged, &keys).is_err());
        let signed = release_manifest(src.path(), &m, &bytes, Some(("kit-1", &k)));
        let mut bad = bytes.clone();
        *bad.last_mut().unwrap() ^= 1;
        assert!(verify(&bad, &signed, &keys).unwrap_err().to_string().contains("checksum"));
        // A Circuit-style signature over the same hash doesn't count.
        use ed25519_dalek::Signer;
        let circuit_sig = k.sign(&crate::package::signed_message(&m.id, &m.version, &signed.package.sha256));
        let mut cross = signed.clone();
        cross.package.signature = Some(base64::engine::general_purpose::STANDARD.encode(circuit_sig.to_bytes()));
        assert!(verify(&bytes, &cross, &keys).is_err());
    }

    #[test]
    fn manifest_only_hooks_need_no_signature_but_must_be_compatible() {
        let src = tempfile::tempdir().unwrap();
        source(src.path(), false);
        let (m, bytes) = pack(src.path()).unwrap();
        let rel = release_manifest(src.path(), &m, &bytes, None);
        let root = tempfile::tempdir().unwrap();
        let old_kit = Version::new(0, 0, 9);
        let err = install(root.path(), &rel, &bytes, &[], "test", &old_kit, None).unwrap_err();
        assert!(err.to_string().contains("needs Kit"), "{err}");
        assert!(installed(root.path()).is_empty(), "nothing changed");
        install(root.path(), &rel, &bytes, &[], "test", &Version::new(0, 1, 4), None).unwrap();
    }

    #[test]
    fn mismatched_contents_and_hand_installs_are_refused() {
        let src = tempfile::tempdir().unwrap();
        source(src.path(), false);
        let (m, bytes) = pack(src.path()).unwrap();
        let mut rel = release_manifest(src.path(), &m, &bytes, None);
        rel.manifest.version = "9.9.9".into();
        let root = tempfile::tempdir().unwrap();
        assert!(install(root.path(), &rel, &bytes, &[], "t", &Version::new(0, 1, 4), None).is_err());
        assert!(std::fs::read_dir(root.path()).unwrap().next().is_none(), "staging cleaned up");

        std::fs::create_dir_all(root.path().join("manual")).unwrap();
        std::fs::write(
            root.path().join("manual/hook.toml"),
            "id = \"manual\"\nname = \"M\"\ngroup = \"desktop\"\naccess = \"open\"\n",
        )
        .unwrap();
        assert_eq!(installed(root.path()).len(), 1);
        assert!(uninstall(root.path(), "manual").unwrap_err().to_string().contains("by hand"));
        assert!(uninstall(root.path(), "../etc").is_err());
    }

    #[test]
    fn program_matching_only_allows_declared_exporters() {
        let src = tempfile::tempdir().unwrap();
        source(src.path(), true);
        let m = HookManifest::load(src.path()).unwrap();
        assert!(is_program(&m, "bin/linux-x86_64/demo"));
        assert!(is_program(&m, "bin/windows-x86_64/demo.exe"));
        assert!(!is_program(&m, "bin/linux-x86_64/other"));
        assert!(!is_program(&m, "bin/a/b/demo"));
        assert!(!is_program(&m, "schemas/config.toml"));
    }
}
