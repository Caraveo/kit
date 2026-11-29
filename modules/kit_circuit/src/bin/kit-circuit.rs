//! `kit-circuit`: pack and check Circuit packages (used by release CI and by
//! community publishers).
//!
//!   kit-circuit pack <source-dir> [--out <dir>]   → <id>-<version>.kitcircuit + circuit.json
//!   kit-circuit check <source-dir>                → validate circuit.toml
//!   kit-circuit verify <package> <circuit.json>   → checksum (and signature) check
//!   kit-circuit install <source-dir> <project>     → pack and install a local build into a project
//!                                                    (for testing before publishing; same checks)
//!   kit-circuit check-native <project> <id>       → verify and stage native code without executing it
//!
//! Platform Hooks (Hook Manager):
//!
//!   kit-circuit hook-pack <source-dir> [--out <dir>]  → <id>-<version>.kithook + hook.json
//!   kit-circuit hook-verify <package> <hook.json>     → checksum and signature check
//!   kit-circuit hook-install <source-dir> [--root <dir>]
//!                                                    → pack and install a local Hook build for this user
//!                                                      (default root: the Kit settings folder's hook/)
//!   kit-circuit hook-uninstall <id> [--root <dir>]
//!
//! Set `KIT_CIRCUIT_SIGNING_KEY` (base64 Ed25519 secret, from a CI secret, never
//! a file in the repo) and `KIT_CIRCUIT_KEY_ID` to sign while packing. Verify
//! signed releases with the same variables, or with `KIT_CIRCUIT_PUBLIC_KEY`
//! (base64 Ed25519 public key) and `KIT_CIRCUIT_KEY_ID`.

use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use base64::Engine;
use kit_circuit::{hooks, package};

fn main() {
    if let Err(e) = run() {
        eprintln!("kit-circuit: {e:#}");
        std::process::exit(1);
    }
}

fn signing_key() -> Result<Option<(String, ed25519_dalek::SigningKey)>> {
    let secret = match std::env::var("KIT_CIRCUIT_SIGNING_KEY") {
        Ok(secret) if !secret.trim().is_empty() => secret,
        _ => return Ok(None),
    };
    let raw: [u8; 32] = base64::engine::general_purpose::STANDARD
        .decode(secret.trim())?
        .try_into()
        .map_err(|_| anyhow::anyhow!("KIT_CIRCUIT_SIGNING_KEY must be 32 bytes"))?;
    let key_id = std::env::var("KIT_CIRCUIT_KEY_ID").context("set KIT_CIRCUIT_KEY_ID with the signing key")?;
    Ok(Some((key_id, ed25519_dalek::SigningKey::from_bytes(&raw))))
}

fn flag(args: &[String], name: &str) -> Result<Option<PathBuf>> {
    match args.iter().position(|a| a == name) {
        Some(i) => Ok(Some(PathBuf::from(args.get(i + 1).with_context(|| format!("{name} <dir>"))?))),
        None => Ok(None),
    }
}

/// Keys to verify with: `KIT_CIRCUIT_PUBLIC_KEY`, or the signing key's public half.
fn verify_keys() -> Result<Vec<package::PublisherKey>> {
    Ok(if let Ok(public_key) = std::env::var("KIT_CIRCUIT_PUBLIC_KEY") {
        vec![package::PublisherKey {
            key_id: std::env::var("KIT_CIRCUIT_KEY_ID").context("set KIT_CIRCUIT_KEY_ID with the public key")?,
            public_key,
        }]
    } else if let Some((key_id, key)) = signing_key()? {
        vec![package::PublisherKey {
            key_id,
            public_key: base64::engine::general_purpose::STANDARD.encode(key.verifying_key().to_bytes()),
        }]
    } else {
        Vec::new()
    })
}

/// A signing key used once, for a local install of the developer's own build.
fn throwaway_key() -> ed25519_dalek::SigningKey {
    let mut seed = [0u8; 32];
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    seed[..16].copy_from_slice(&nanos.to_le_bytes());
    seed[16..20].copy_from_slice(&std::process::id().to_le_bytes());
    ed25519_dalek::SigningKey::from_bytes(&package::sha256_bytes(&seed))
}

/// If some `[entry.native]` files aren't built here, a copy of the source
/// whose manifest lists only the ones that are (for local installs).
fn local_native_subset(src: &std::path::Path) -> Result<Option<tempfile::TempDir>> {
    let text = std::fs::read_to_string(src.join("circuit.toml"))?;
    let mut doc: toml::Table = text.parse()?;
    let Some(native) = doc.get_mut("entry").and_then(|e| e.get_mut("native")).and_then(|n| n.as_table_mut()) else {
        return Ok(None);
    };
    let missing: Vec<String> = native
        .iter()
        .filter(|(_, path)| !path.as_str().is_some_and(|p| src.join(p).is_file()))
        .map(|(target, _)| target.clone())
        .collect();
    if missing.is_empty() {
        return Ok(None);
    }
    for target in &missing {
        native.remove(target);
    }
    eprintln!("kit-circuit: not built here, left out of this local install: {}", missing.join(", "));
    let tmp = tempfile::tempdir()?;
    copy_source(src, tmp.path())?;
    std::fs::write(tmp.path().join("circuit.toml"), toml::to_string_pretty(&doc)?)?;
    Ok(Some(tmp))
}

fn copy_source(from: &std::path::Path, to: &std::path::Path) -> Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let name = entry.file_name();
        let n = name.to_string_lossy();
        if n.starts_with('.') || n == "target" || n == "dist" {
            continue;
        }
        let ty = entry.file_type()?;
        if ty.is_dir() {
            copy_source(&entry.path(), &to.join(&name))?;
        } else if ty.is_file() {
            std::fs::copy(entry.path(), to.join(&name))?;
        }
    }
    Ok(())
}

fn run() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("pack") => {
            let src = PathBuf::from(args.get(1).context("pack <source-dir>")?);
            let out = match args.iter().position(|a| a == "--out") {
                Some(i) => PathBuf::from(args.get(i + 1).context("--out <dir>")?),
                None => src.join("dist"),
            };
            let (manifest, bytes) = package::pack(&src)?;
            let signer = signing_key()?;
            if !manifest.entry.native.is_empty() && signer.is_none() {
                bail!("native Circuit releases must be signed; set KIT_CIRCUIT_SIGNING_KEY and KIT_CIRCUIT_KEY_ID");
            }
            let release = package::release_manifest(
                &manifest,
                &bytes,
                package::read_notes(&src, &manifest),
                signer.as_ref().map(|(id, k)| (id.as_str(), k)),
            );
            std::fs::create_dir_all(&out)?;
            std::fs::write(out.join(&release.package.file), &bytes)?;
            std::fs::write(out.join("circuit.json"), serde_json::to_string_pretty(&release)?)?;
            println!(
                "{} {} → {} ({} bytes, sha256 {}{})",
                manifest.circuit.id,
                manifest.circuit.version,
                out.join(&release.package.file).display(),
                bytes.len(),
                release.package.sha256,
                if signer.is_some() { ", signed" } else { "" }
            );
        }
        Some("check") => {
            let m = kit_circuit::Manifest::load(&PathBuf::from(args.get(1).context("check <source-dir>")?))?;
            println!("{} {} is valid", m.circuit.id, m.circuit.version);
        }
        Some("verify") => {
            let bytes = std::fs::read(args.get(1).context("verify <package> <circuit.json>")?)?;
            let release: package::ReleaseManifest = serde_json::from_str(&std::fs::read_to_string(
                args.get(2).context("verify <package> <circuit.json>")?,
            )?)?;
            let keys = if let Ok(public_key) = std::env::var("KIT_CIRCUIT_PUBLIC_KEY") {
                vec![package::PublisherKey {
                    key_id: std::env::var("KIT_CIRCUIT_KEY_ID")
                        .context("set KIT_CIRCUIT_KEY_ID with the public key")?,
                    public_key,
                }]
            } else if let Some((key_id, key)) = signing_key()? {
                vec![package::PublisherKey {
                    key_id,
                    public_key: base64::engine::general_purpose::STANDARD.encode(key.verifying_key().to_bytes()),
                }]
            } else {
                Vec::new()
            };
            package::verify(&bytes, &release, &keys)?;
            println!("ok: sha256 {}", release.package.sha256);
        }
        Some("install") => {
            let src = PathBuf::from(args.get(1).context("install <source-dir> <project>")?);
            let project = PathBuf::from(args.get(2).context("install <source-dir> <project>")?);
            if !project.join("kit.project").is_file() {
                bail!("{} is not a Kit project (no kit.project)", project.display());
            }
            // Native entries not built on this machine are left out of a
            // local install (release CI builds every one).
            let staged = local_native_subset(&src)?;
            let pack_dir = staged.as_ref().map_or(src.as_path(), |t| t.path());
            let (manifest, bytes) = package::pack(pack_dir)?;
            // Native code must be signed: use the configured key, or a
            // throwaway key trusted for this local install only.
            let signer = match signing_key()? {
                Some(s) => Some(s),
                None if !manifest.entry.native.is_empty() => {
                    eprintln!("kit-circuit: signing this local build's native code with a one-time key");
                    Some(("local".to_owned(), throwaway_key()))
                }
                None => None,
            };
            let keys = signer
                .as_ref()
                .map(|(key_id, key)| {
                    vec![package::PublisherKey {
                        key_id: key_id.clone(),
                        public_key: base64::engine::general_purpose::STANDARD.encode(key.verifying_key().to_bytes()),
                    }]
                })
                .unwrap_or_default();
            let release = package::release_manifest(
                &manifest,
                &bytes,
                package::read_notes(pack_dir, &manifest),
                signer.as_ref().map(|(id, key)| (id.as_str(), key)),
            );
            kit_circuit::install::install(
                &project,
                &release,
                &bytes,
                &keys,
                &format!("local build of {}", src.display()),
            )?;
            println!(
                "installed {} {} into {} (sha256 {})",
                manifest.circuit.id,
                manifest.circuit.version,
                project.display(),
                release.package.sha256
            );
        }
        Some("check-native") => {
            let project = PathBuf::from(args.get(1).context("check-native <project> <id>")?);
            let id = args.get(2).context("check-native <project> <id>")?;
            let native = kit_circuit::native::prepare(&project, id)?;
            println!(
                "{} {}: signed package verified; publisher identity is not authenticated\nKey SHA-256: {}",
                native.id, native.version, native.publisher_key_sha256
            );
        }
        Some("hook-pack") => {
            let src = PathBuf::from(args.get(1).context("hook-pack <source-dir>")?);
            let out = flag(&args, "--out")?.unwrap_or_else(|| src.join("dist"));
            let (manifest, bytes) = hooks::pack(&src)?;
            let signer = signing_key()?;
            if manifest.export.is_some() && signer.is_none() {
                bail!("Hooks with an exporter must be signed; set KIT_CIRCUIT_SIGNING_KEY and KIT_CIRCUIT_KEY_ID");
            }
            let release = hooks::release_manifest(&src, &manifest, &bytes, signer.as_ref().map(|(id, k)| (id.as_str(), k)));
            std::fs::create_dir_all(&out)?;
            std::fs::write(out.join(&release.package.file), &bytes)?;
            std::fs::write(out.join("hook.json"), serde_json::to_string_pretty(&release)?)?;
            println!(
                "{} {} → {} ({} bytes, sha256 {}{})",
                manifest.id,
                manifest.version,
                out.join(&release.package.file).display(),
                bytes.len(),
                release.package.sha256,
                if signer.is_some() { ", signed" } else { "" }
            );
        }
        Some("hook-verify") => {
            let bytes = std::fs::read(args.get(1).context("hook-verify <package> <hook.json>")?)?;
            let release: hooks::HookReleaseManifest = serde_json::from_str(&std::fs::read_to_string(
                args.get(2).context("hook-verify <package> <hook.json>")?,
            )?)?;
            hooks::verify(&bytes, &release, &verify_keys()?)?;
            println!("ok: sha256 {}", release.package.sha256);
        }
        Some("hook-install") => {
            let src = PathBuf::from(args.get(1).context("hook-install <source-dir>")?);
            let root = match flag(&args, "--root")? {
                Some(r) => r,
                None => hooks::user_root().context("no Kit settings folder on this computer; pass --root")?,
            };
            let (manifest, bytes) = hooks::pack(&src)?;
            // A local build is the developer's own code: sign it with the
            // configured key, or a throwaway key trusted for this install only.
            let (key_id, key) = signing_key()?.unwrap_or_else(|| ("local".into(), throwaway_key()));
            let keys = vec![package::PublisherKey {
                key_id: key_id.clone(),
                public_key: base64::engine::general_purpose::STANDARD.encode(key.verifying_key().to_bytes()),
            }];
            let release = hooks::release_manifest(&src, &manifest, &bytes, Some((&key_id, &key)));
            hooks::install(
                &root,
                &release,
                &bytes,
                &keys,
                &format!("local build of {}", src.display()),
                &kit_circuit::manifest::kit_version(),
                None,
            )?;
            println!("installed {} {} into {}", manifest.id, manifest.version, root.join(&manifest.id).display());
        }
        Some("hook-uninstall") => {
            let id = args.get(1).context("hook-uninstall <id>")?;
            let root = match flag(&args, "--root")? {
                Some(r) => r,
                None => hooks::user_root().context("no Kit settings folder on this computer; pass --root")?,
            };
            hooks::uninstall(&root, id)?;
            println!("removed {id}");
        }
        _ => bail!(
            "usage: kit-circuit pack <dir> [--out <dir>] | check <dir> | verify <package> <circuit.json> | install <dir> <project> | check-native <project> <id> | hook-pack <dir> [--out <dir>] | hook-verify <package> <hook.json> | hook-install <dir> [--root <dir>] | hook-uninstall <id> [--root <dir>]"
        ),
    }
    Ok(())
}
