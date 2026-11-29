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
            let (manifest, bytes) = package::pack(&src)?;
            let signer = signing_key()?;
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
                package::read_notes(&src, &manifest),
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
            let (key_id, key) = signing_key()?.unwrap_or_else(|| {
                let mut seed = [0u8; 32];
                let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
                seed[..16].copy_from_slice(&nanos.to_le_bytes());
                seed[16..20].copy_from_slice(&std::process::id().to_le_bytes());
                ("local".into(), ed25519_dalek::SigningKey::from_bytes(&package::sha256_bytes(&seed)))
            });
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
