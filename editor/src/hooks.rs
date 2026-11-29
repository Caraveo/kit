//! **Hooks**: Kit's export platform modules, one folder per platform
//! (`hooks/<id>/hook.toml`; see hooks/README.md in the repository).
//!
//! The manifests in the repository's `hooks/` folder are built into the
//! editor. A hook installed next to the editor (`hooks/<id>/`) replaces the
//! built-in one with the same id, which is how a licensed platform (a
//! "Request access" console) gains an exporter.

use anyhow::{Context, Result};
use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    Desktop,
    Web,
    Mobile,
    Console,
}

/// Can Kit build this platform?
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    /// Kit exports it itself.
    Open,
    /// The platform holder licenses the tools: developers apply for access.
    Request,
    /// Not supported yet.
    Planned,
}

/// An installed hook's exporter: a program in the hook's folder.
#[derive(Debug, PartialEq, Eq)]
pub struct External {
    pub dir: PathBuf,
    pub command: String,
    pub args: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Capabilities {
    pub export_targets: &'static [&'static str],
    pub export_formats: &'static [&'static str],
    pub runtime_services: &'static [&'static str],
    pub publishing_actions: &'static [PublishingAction],
    pub rex_authentication: bool,
    pub platform_identity: bool,
    pub publishing_authentication: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PublishingAction {
    pub id: &'static str,
    pub mode: &'static str,
    pub description: &'static str,
}

/// One export platform (from a hook manifest). `Copy`, with `'static` text:
/// hooks are loaded once per editor run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Platform {
    pub id: &'static str,
    pub name: &'static str,
    /// A glyph for the platform card (no brand logos).
    pub icon: &'static str,
    pub group: Group,
    pub access: Access,
    pub summary: &'static str,
    pub request_url: Option<&'static str>,
    pub request_label: Option<&'static str>,
    pub requirements: &'static [&'static str],
    pub version: Option<&'static str>,
    pub kit: Option<&'static str>,
    pub supported_platforms: &'static [&'static str],
    pub permissions: &'static [&'static str],
    pub capabilities: Capabilities,
    /// Set by an installed (licensed) hook.
    pub export: Option<&'static External>,
}

#[derive(Deserialize)]
struct Manifest {
    id: String,
    name: String,
    #[serde(default)]
    icon: String,
    group: String,
    access: String,
    #[serde(default)]
    summary: String,
    request_url: Option<String>,
    request_label: Option<String>,
    #[serde(default)]
    requirements: Vec<String>,
    version: Option<String>,
    kit: Option<String>,
    #[serde(default)]
    platforms: Vec<String>,
    #[serde(default)]
    permissions: Vec<String>,
    #[serde(default)]
    capabilities: CapabilitiesSection,
    export: Option<ExportSection>,
}

#[derive(Default, Deserialize)]
struct CapabilitiesSection {
    #[serde(default)]
    export: ExportCapabilities,
    #[serde(default)]
    authentication: AuthenticationCapabilities,
    #[serde(default)]
    runtime: RuntimeCapabilities,
    #[serde(default)]
    publishing: PublishingCapabilities,
}

#[derive(Default, Deserialize)]
struct ExportCapabilities {
    #[serde(default)]
    targets: Vec<String>,
    #[serde(default)]
    formats: Vec<String>,
}

#[derive(Default, Deserialize)]
struct AuthenticationCapabilities {
    #[serde(default)]
    rex: bool,
    #[serde(default)]
    platform_identity: bool,
    #[serde(default)]
    publishing: bool,
}

#[derive(Default, Deserialize)]
struct RuntimeCapabilities {
    #[serde(default)]
    services: Vec<String>,
}

#[derive(Deserialize)]
struct PublishingCapabilities {
    #[serde(default)]
    actions: Vec<PublishingActionManifest>,
}

impl Default for PublishingCapabilities {
    fn default() -> Self {
        Self { actions: Vec::new() }
    }
}

#[derive(Deserialize)]
struct PublishingActionManifest {
    id: String,
    mode: String,
    description: String,
}

#[derive(Deserialize)]
struct ExportSection {
    command: String,
    #[serde(default)]
    args: Vec<String>,
}

/// The repository's hook manifests, built in.
const BUILTIN: &[&str] = &[
    include_str!("../../hooks/linux/hook.toml"),
    include_str!("../../hooks/windows/hook.toml"),
    include_str!("../../hooks/mac/hook.toml"),
    include_str!("../../hooks/steam/hook.toml"),
    include_str!("../../hooks/web/hook.toml"),
    include_str!("../../hooks/android/hook.toml"),
    include_str!("../../hooks/ios/hook.toml"),
    include_str!("../../hooks/xbox/hook.toml"),
    include_str!("../../hooks/ps5/hook.toml"),
    include_str!("../../hooks/ps4/hook.toml"),
    include_str!("../../hooks/switch/hook.toml"),
];

fn leak(s: String) -> &'static str {
    Box::leak(s.into_boxed_str())
}

/// Parse a manifest; `dir` is set for installed hooks (needed for `[export]`).
pub fn parse(text: &str, dir: Option<&Path>) -> Result<Platform> {
    let m: Manifest = toml::from_str(text).context("reading hook.toml")?;
    anyhow::ensure!(
        !m.id.is_empty() && m.id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'),
        "a hook's id must be a simple folder name"
    );
    let group = match m.group.as_str() {
        "desktop" => Group::Desktop,
        "web" => Group::Web,
        "mobile" => Group::Mobile,
        "console" => Group::Console,
        other => anyhow::bail!("unknown hook group `{other}`"),
    };
    let access = match m.access.as_str() {
        "open" => Access::Open,
        "request" => Access::Request,
        "planned" => Access::Planned,
        other => anyhow::bail!("unknown hook access `{other}`"),
    };
    let export = match (m.export, dir) {
        (Some(e), Some(dir)) => {
            anyhow::ensure!(
                !e.command.contains("..") && !Path::new(&e.command).is_absolute(),
                "a hook's export command must be a program inside its folder"
            );
            Some(&*Box::leak(Box::new(External { dir: dir.to_path_buf(), command: e.command, args: e.args })))
        }
        _ => None,
    };
    let requirements: Vec<&'static str> = m.requirements.into_iter().map(leak).collect();
    let supported_platforms: Vec<&'static str> = m.platforms.into_iter().map(leak).collect();
    let permissions: Vec<&'static str> = m.permissions.into_iter().map(leak).collect();
    let publishing_actions: Vec<PublishingAction> = m
        .capabilities
        .publishing
        .actions
        .into_iter()
        .map(|a| PublishingAction { id: leak(a.id), mode: leak(a.mode), description: leak(a.description) })
        .collect();
    Ok(Platform {
        id: leak(m.id),
        name: leak(m.name),
        icon: if m.icon.is_empty() { "◇" } else { leak(m.icon) },
        group,
        access,
        summary: leak(m.summary),
        request_url: m.request_url.map(leak),
        request_label: m.request_label.map(leak),
        requirements: Box::leak(requirements.into_boxed_slice()),
        version: m.version.map(leak),
        kit: m.kit.map(leak),
        supported_platforms: Box::leak(supported_platforms.into_boxed_slice()),
        permissions: Box::leak(permissions.into_boxed_slice()),
        capabilities: Capabilities {
            export_targets: Box::leak(
                m.capabilities.export.targets.into_iter().map(leak).collect::<Vec<_>>().into_boxed_slice(),
            ),
            export_formats: Box::leak(
                m.capabilities.export.formats.into_iter().map(leak).collect::<Vec<_>>().into_boxed_slice(),
            ),
            runtime_services: Box::leak(
                m.capabilities.runtime.services.into_iter().map(leak).collect::<Vec<_>>().into_boxed_slice(),
            ),
            publishing_actions: Box::leak(publishing_actions.into_boxed_slice()),
            rex_authentication: m.capabilities.authentication.rex,
            platform_identity: m.capabilities.authentication.platform_identity,
            publishing_authentication: m.capabilities.authentication.publishing,
        },
        export,
    })
}

/// Where installed hooks live, next to the editor.
pub fn install_dirs(bin_dir: &Path) -> Vec<PathBuf> {
    let mut dirs = vec![bin_dir.join("hooks"), bin_dir.join("../Resources/hooks"), bin_dir.join("../share/kit/hooks")];
    if let Some(config) = crate::export::config_dir() {
        dirs.push(config.join("hooks"));
    }

    dirs
}

/// Whether the project opted into the generic Hook Manager Circuit.
pub fn hook_manager_enabled(project_root: &Path) -> bool {
    kit_circuit::install::installed(project_root)
        .ok()
        .and_then(|installed| installed.into_iter().find(|i| i.lock.id == "kit.hook-manager"))
        .is_some_and(|hook_manager| hook_manager.lock.enabled && hook_manager.problem.is_none())
}

/// Built-in hooks, overridden or extended by hooks installed in `dirs`.
pub fn load(dirs: &[PathBuf]) -> Vec<Platform> {
    let mut hooks: Vec<Platform> = BUILTIN.iter().map(|t| parse(t, None).expect("built-in hook.toml")).collect();
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(dir) else { continue };
        let mut found: Vec<PathBuf> = entries
            .flatten()
            .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
            .map(|e| e.path())
            .filter(|p| p.join("hook.toml").is_file())
            .collect();
        found.sort();
        for hook_dir in found {
            let parsed = std::fs::read_to_string(hook_dir.join("hook.toml"))
                .map_err(anyhow::Error::from)
                .and_then(|t| parse(&t, Some(&hook_dir)));
            match parsed {
                Ok(h) => match hooks.iter_mut().find(|x| x.id == h.id) {
                    Some(existing) => *existing = h,
                    None => hooks.push(h),
                },
                Err(e) => log::warn!("hook {}: {e:#}", hook_dir.display()),
            }
        }
    }
    hooks
}

fn registry() -> &'static Mutex<&'static [Platform]> {
    static HOOKS: OnceLock<Mutex<&'static [Platform]>> = OnceLock::new();
    HOOKS.get_or_init(|| Mutex::new(&[]))
}

/// Reload installed hooks so a Hook Manager install is visible without
/// restarting the editor.
pub fn reload() {
    let bin_dir = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf)).unwrap_or_default();
    let loaded: &'static [Platform] = Box::leak(load(&install_dirs(&bin_dir)).into_boxed_slice());
    *registry().lock().expect("hook registry lock poisoned") = loaded;
}

/// Every export platform.
pub fn all() -> &'static [Platform] {
    let mut hooks = registry().lock().expect("hook registry lock poisoned");
    if hooks.is_empty() {
        let bin_dir = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf)).unwrap_or_default();
        *hooks = Box::leak(load(&install_dirs(&bin_dir)).into_boxed_slice());
    }
    *hooks
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_hooks_cover_every_platform() {
        let ids: Vec<&str> = load(&[]).iter().map(|h| h.id).collect();
        assert_eq!(ids, ["linux", "windows", "mac", "steam", "web", "android", "ios", "xbox", "ps5", "ps4", "switch"]);
        for h in load(&[]) {
            if h.access == Access::Request {
                assert!(h.request_url.is_some_and(|u| u.starts_with("https://")), "{} has a Request access link", h.id);
                assert!(!h.requirements.is_empty());
            }
            assert!(h.export.is_none(), "built-in hooks have no external exporter");
        }
    }

    #[test]
    fn installed_hooks_replace_builtins() {
        let dir = std::env::temp_dir().join(format!("kit_hooks_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("switch")).unwrap();
        std::fs::create_dir_all(dir.join("broken")).unwrap();
        std::fs::write(
            dir.join("switch/hook.toml"),
            "id = \"switch\"\nname = \"Nintendo Switch\"\ngroup = \"console\"\naccess = \"request\"\n\
             [export]\ncommand = \"export.sh\"\nargs = [\"{project}\", \"{out}\"]\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("broken/hook.toml"),
            "id = \"../evil\"\nname = \"x\"\ngroup = \"console\"\naccess = \"open\"\n",
        )
        .unwrap();
        let hooks = load(&[dir.clone()]);
        let switch = hooks.iter().find(|h| h.id == "switch").unwrap();
        let export = switch.export.expect("installed hook brings its exporter");
        assert_eq!(export.dir, dir.join("switch"));
        assert_eq!(export.command, "export.sh");
        assert_eq!(hooks.len(), 11, "the broken hook is skipped, not added");
        assert!(parse(
            "id = \"x\"\nname = \"x\"\ngroup = \"desktop\"\naccess = \"open\"\n[export]\ncommand = \"../../bin/sh\"\n",
            Some(&dir)
        )
        .is_err());
    }

    #[test]
    fn steam_declares_capabilities_without_an_exporter() {
        let steam = parse(include_str!("../../hooks/steam/hook.toml"), None).unwrap();
        assert_eq!(steam.version, Some("0.1.0"));
        assert_eq!(steam.kit, Some(">=0.1.3, <0.2.0"));
        assert_eq!(steam.capabilities.export_targets, ["steam"]);
        assert!(steam.capabilities.rex_authentication);
        assert!(steam.capabilities.platform_identity);
        assert!(steam.capabilities.publishing_authentication);
        assert!(steam.capabilities.publishing_actions.iter().any(|a| a.id == "upload-build"));
        assert!(steam.export.is_none(), "Steam must not claim an exporter without Steamworks tooling");
    }

    #[test]
    fn installed_steam_hook_replaces_request_access() {
        let dir = std::env::temp_dir().join(format!("kit_steam_hook_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("steam")).unwrap();
        std::fs::write(
            dir.join("steam/hook.toml"),
            "id = \"steam\"\nname = \"Steam\"\ngroup = \"desktop\"\naccess = \"request\"\n\
             schema = 1\nversion = \"0.1.0\"\nkit = \">=0.1.3, <0.2.0\"\nplatforms = [\"windows\", \"linux\", \"macos\"]\n\
             [export]\ncommand = \"export\"\nargs = [\"--project\", \"{project}\", \"--out\", \"{out}\"]\n",
        )
        .unwrap();
        let steam = load(&[dir.clone()]).into_iter().find(|h| h.id == "steam").unwrap();
        assert!(matches!(steam.access, Access::Request));
        assert_eq!(steam.export.unwrap().command, "export");
        assert!(crate::export::availability(&steam, &dir).can_export());
        let _ = std::fs::remove_dir_all(dir);
    }
}
