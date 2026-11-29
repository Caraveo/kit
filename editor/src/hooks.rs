//! **Hooks**: Kit's export platform modules, one folder per platform
//! (`hook/<id>/hook.toml`; see hook/README.md in the repository).
//!
//! The manifests in the repository's `hook/` folder are built into the
//! editor. A hook installed next to the editor (`hook/<id>/`) replaces the
//! built-in one with the same id, which is how a licensed platform (a
//! "Request access" console) gains an exporter.

use anyhow::Result;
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
    /// The program for this computer, relative to `dir` (`{target}` resolved).
    pub command: String,
    pub args: Vec<String>,
    /// 0: run once with `args`. 1: staged protocol (see `kit_hook_sdk::protocol`).
    pub protocol: u32,
    /// Kit desktop builds the Hook packages (`windows`, `linux`, `mac`).
    pub builds: Vec<String>,
    /// Settings key (`section.field`) choosing which of `builds` to make.
    pub builds_setting: String,
    /// The Hook's settings form, inside `dir`.
    pub config_schema: Option<PathBuf>,
    /// The full manifest (id, version, capabilities...).
    pub manifest: kit_hook_sdk::HookManifest,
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

/// The repository's hook manifests, built in.
const BUILTIN: &[&str] = &[
    include_str!("../../hook/linux/hook.toml"),
    include_str!("../../hook/windows/hook.toml"),
    include_str!("../../hook/mac/hook.toml"),
    include_str!("../../hook/steam/hook.toml"),
    include_str!("../../hook/web/hook.toml"),
    include_str!("../../hook/android/hook.toml"),
    include_str!("../../hook/ios/hook.toml"),
    include_str!("../../hook/xbox/hook.toml"),
    include_str!("../../hook/ps5/hook.toml"),
    include_str!("../../hook/ps4/hook.toml"),
    include_str!("../../hook/switch/hook.toml"),
];

fn leak(s: String) -> &'static str {
    Box::leak(s.into_boxed_str())
}

/// Parse a manifest; `dir` is set for installed hooks (needed for `[export]`).
pub fn parse(text: &str, dir: Option<&Path>) -> Result<Platform> {
    let m = kit_hook_sdk::HookManifest::parse(text).map_err(|e| anyhow::anyhow!("{e}"))?;
    m.validate().map_err(|e| anyhow::anyhow!("{e}"))?;
    let group = match m.group.as_str() {
        "desktop" => Group::Desktop,
        "web" => Group::Web,
        "mobile" => Group::Mobile,
        _ => Group::Console,
    };
    let access = match m.access.as_str() {
        "open" => Access::Open,
        "request" => Access::Request,
        _ => Access::Planned,
    };
    let export = match (&m.export, dir) {
        (Some(e), Some(dir)) => Some(&*Box::leak(Box::new(External {
            dir: dir.to_path_buf(),
            command: e.program_for(&kit_hook_sdk::host_target()),
            args: e.args.clone(),
            protocol: e.protocol,
            builds: e.builds.clone(),
            builds_setting: e.builds_setting.clone(),
            config_schema: m.config_schema.as_ref().map(|p| dir.join(p)),
            manifest: m.clone(),
        }))),
        _ => None,
    };
    let strings = |v: &[String]| -> &'static [&'static str] {
        Box::leak(v.iter().cloned().map(leak).collect::<Vec<_>>().into_boxed_slice())
    };
    let permissions: Vec<String> = m.permissions.iter().map(|p| p.id().to_owned()).collect();
    let publishing_actions: Vec<PublishingAction> = m
        .capabilities
        .publishing
        .actions
        .iter()
        .map(|a| PublishingAction {
            id: leak(a.id.clone()),
            mode: a.mode.as_str(),
            description: leak(a.description.clone()),
        })
        .collect();
    let caps = &m.capabilities;
    Ok(Platform {
        id: leak(m.id.clone()),
        name: leak(m.name.clone()),
        icon: if m.icon.is_empty() { "◇" } else { leak(m.icon.clone()) },
        group,
        access,
        summary: leak(m.summary.clone()),
        request_url: m.request_url.clone().map(leak),
        request_label: m.request_label.clone().map(leak),
        requirements: strings(&m.requirements),
        version: (!m.version.is_empty()).then(|| leak(m.version.clone())),
        kit: (!m.kit.is_empty()).then(|| leak(m.kit.clone())),
        supported_platforms: strings(&m.platforms),
        permissions: strings(&permissions),
        capabilities: Capabilities {
            export_targets: strings(&caps.export.targets),
            export_formats: strings(&caps.export.formats),
            runtime_services: strings(&caps.runtime.services),
            publishing_actions: Box::leak(publishing_actions.into_boxed_slice()),
            rex_authentication: caps.authentication.rex,
            platform_identity: caps.authentication.platform_identity,
            publishing_authentication: caps.authentication.publishing,
        },
        export,
    })
}

/// Where installed hooks live, next to the editor.
pub fn install_dirs(bin_dir: &Path) -> Vec<PathBuf> {
    let mut dirs = vec![bin_dir.join("hook"), bin_dir.join("../Resources/hook"), bin_dir.join("../share/kit/hook")];
    // Hook Manager installs (the same folder kit_circuit::hooks installs into).
    if let Some(root) = kit_circuit::hooks::user_root() {
        dirs.push(root);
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
            // Staging/old copies of an install in progress are hidden.
            .filter(|p| !p.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.')))
            .collect();
        found.sort();
        for hook_dir in found {
            let parsed = std::fs::read_to_string(hook_dir.join("hook.toml"))
                .map_err(anyhow::Error::from)
                .and_then(|t| parse(&t, Some(&hook_dir)));
            let folder = hook_dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let parsed = parsed.and_then(|h| {
                anyhow::ensure!(h.id == folder, "its id `{}` doesn't match its folder `{folder}`", h.id);
                Ok(h)
            });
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
        let steam = parse(include_str!("../../hook/steam/hook.toml"), None).unwrap();
        assert_eq!(steam.version, Some("0.1.4"));
        assert_eq!(steam.kit, Some(">=0.1.4, <0.2.0"));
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

    #[test]
    fn the_real_steam_hook_loads_as_a_staged_hook_once_installed() {
        let dir = std::env::temp_dir().join(format!("kit_real_steam_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let steam = dir.join("steam");
        let target = kit_hook_sdk::host_target();
        std::fs::create_dir_all(steam.join("bin").join(&target)).unwrap();
        std::fs::create_dir_all(steam.join("schemas")).unwrap();
        std::fs::write(steam.join("hook.toml"), include_str!("../../hook/steam/hook.toml")).unwrap();
        std::fs::write(steam.join("schemas/config.toml"), include_str!("../../hook/steam/schemas/config.toml")).unwrap();
        let exe = if cfg!(windows) { "kit-hook-steam.exe" } else { "kit-hook-steam" };
        std::fs::write(steam.join("bin").join(&target).join(exe), b"x").unwrap();

        // Built in (no folder): still a Request access card.
        assert!(load(&[]).into_iter().find(|h| h.id == "steam").unwrap().export.is_none());
        // Installed: a staged exporter with Kit builds and a settings form.
        let installed = load(&[dir.clone()]).into_iter().find(|h| h.id == "steam").unwrap();
        let ext = installed.export.expect("installed Steam has an exporter");
        assert_eq!(ext.protocol, 1);
        assert_eq!(ext.builds, ["windows", "linux", "mac"]);
        assert_eq!(ext.builds_setting, "platforms.targets");
        assert!(ext.dir.join(&ext.command).is_file(), "{} resolves for this computer", ext.command);
        let schema = crate::hook_host::load_schema(ext).expect("schema parses");
        assert!(schema.field("application.app_id").is_some());
        let _ = std::fs::remove_dir_all(dir);
    }
}
