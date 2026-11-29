//! The stable contract for Kit platform Hooks.
//!
//! Hooks are platform integrations, not engine Modules and not Circuits. A
//! Hook may contribute editor workflows and export targets, but exported games
//! only receive explicitly enabled runtime capabilities.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub mod protocol;
pub mod schema;

pub const SCHEMA: u32 = 1;

/// The manifest file at the root of every Hook folder and package.
pub const MANIFEST_FILE: &str = "hook.toml";

/// A `hook.toml`. Built-in platform cards only need the identity fields
/// (`id`, `name`, `group`, `access`...); an installable Hook package also
/// declares `schema`, `version`, `kit`, `platforms` and its capabilities (see
/// [`HookManifest::validate_package`]).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HookManifest {
    pub schema: u32,
    pub id: String,
    pub name: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub icon: String,
    /// `desktop` | `web` | `mobile` | `console`.
    pub group: String,
    /// `open` | `request` | `planned`.
    pub access: String,
    pub summary: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request_label: Option<String>,
    pub requirements: Vec<String>,
    pub version: String,
    /// Kit compatibility as a semver requirement, e.g. `>=0.1.3, <0.2.0`.
    pub kit: String,
    /// The Hook Manager Circuit version this Hook needs, e.g. `>=0.1.0`.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub hook_manager: String,
    /// Catalog category, e.g. `game-platforms`.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub category: String,
    /// Host operating systems the Hook runs on (`linux`, `windows`, `macos`).
    pub platforms: Vec<String>,
    /// Host processor architectures (`x86_64`, `aarch64`); empty means any.
    pub architectures: Vec<String>,
    pub dependencies: Vec<Dependency>,
    /// Tools the developer may supply (e.g. the Steamworks SDK); never bundled.
    pub optional_dependencies: Vec<Dependency>,
    pub permissions: Vec<Permission>,
    pub capabilities: Capabilities,
    /// The project settings form, a [`schema::ConfigSchema`] file inside the Hook.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub config_schema: Option<String>,
    /// The exporter program, for Hooks that build or upload games.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub export: Option<ExportCommand>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Dependency {
    pub id: String,
    #[serde(default)]
    pub version: String,
    /// Shown to the developer: what it is and where to get it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

/// A permission, written either as a plain id (`"network.client"`) or as a
/// table with the reason shown to the developer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Permission {
    Id(String),
    Detailed {
        id: String,
        #[serde(default)]
        reason: String,
        #[serde(default)]
        sensitive: bool,
    },
}

impl Permission {
    pub fn id(&self) -> &str {
        match self {
            Self::Id(id) | Self::Detailed { id, .. } => id,
        }
    }

    pub fn reason(&self) -> Option<&str> {
        match self {
            Self::Detailed { reason, .. } if !reason.is_empty() => Some(reason),
            _ => None,
        }
    }
}

/// Permissions a Hook may declare.
pub const PERMISSIONS: &[&str] = &[
    "project.read",
    "project.write",
    "network.client",
    "process.spawn",
    "credentials.platform",
    "editor.ui",
];

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Capabilities {
    pub export: ExportCapabilities,
    pub authentication: AuthenticationCapabilities,
    pub runtime: RuntimeCapabilities,
    pub publishing: PublishingCapabilities,
    pub editor: EditorContributions,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ExportCapabilities {
    pub targets: Vec<String>,
    pub formats: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AuthenticationCapabilities {
    pub rex: bool,
    pub platform_identity: bool,
    pub publishing: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RuntimeCapabilities {
    pub services: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PublishingCapabilities {
    pub actions: Vec<PublishingAction>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublishingAction {
    pub id: String,
    pub mode: PublishingMode,
    pub description: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PublishingMode {
    OfficialApi,
    OfficialCommand,
    LocalPreparation,
    GuidedAction,
    Unsupported,
}

impl PublishingMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::OfficialApi => "official-api",
            Self::OfficialCommand => "official-command",
            Self::LocalPreparation => "local-preparation",
            Self::GuidedAction => "guided-action",
            Self::Unsupported => "unsupported",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct EditorContributions {
    pub workspaces: Vec<String>,
    pub panels: Vec<String>,
    pub asset_templates: Vec<String>,
}

/// `[export]`: a program inside the Hook's folder.
///
/// With `protocol = 0` (the default) Kit runs `command` once with `args`
/// filled in (`{project}`, `{out}`, `{title}`, `{build_id}`, `{kit_dir}`).
/// With `protocol = 1` Kit drives the program in stages
/// (`<command> <stage> --request <file>`) and reads [`protocol::Event`]s.
///
/// `command` may contain `{target}` (e.g. `bin/{target}/kit-hook-steam`),
/// replaced with the host target such as `linux-x86_64`; `.exe` is added on
/// Windows.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ExportCommand {
    pub command: String,
    pub args: Vec<String>,
    pub protocol: u32,
    /// Kit desktop builds the Hook packages (`windows`, `linux`, `mac`).
    pub builds: Vec<String>,
    /// The settings key (`section.field`) listing which of `builds` to make.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub builds_setting: String,
}

impl ExportCommand {
    /// The program's path inside the Hook folder for this host.
    /// Templated commands (`bin/{target}/name`) get `.exe` on Windows;
    /// commands written out in full are used exactly as given.
    pub fn program_for(&self, target: &str) -> String {
        if !self.command.contains("{target}") {
            return self.command.clone();
        }
        let p = self.command.replace("{target}", target);
        if target.starts_with("windows") && !p.ends_with(".exe") { format!("{p}.exe") } else { p }
    }
}

/// This machine's target name, e.g. `linux-x86_64`, `macos-aarch64`.
pub fn host_target() -> String {
    let os = if cfg!(windows) {
        "windows"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else {
        "linux"
    };
    format!("{os}-{}", std::env::consts::ARCH)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HookContext {
    pub project_root: PathBuf,
    pub working_dir: PathBuf,
}

impl HookContext {
    pub fn new(project_root: impl Into<PathBuf>, working_dir: impl Into<PathBuf>) -> Self {
        Self { project_root: project_root.into(), working_dir: working_dir.into() }
    }

    pub fn project_root(&self) -> &Path {
        &self.project_root
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExportTarget {
    pub id: String,
    pub label: String,
    pub platform: String,
}

#[derive(Debug)]
pub enum HookError {
    Message(String),
}

impl std::fmt::Display for HookError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Message(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for HookError {}

pub type HookResult<T = ()> = Result<T, HookError>;

/// Lifecycle contract implemented by a platform Hook.
pub trait Hook {
    fn manifest(&self) -> &HookManifest;
    fn on_install(&mut self, _ctx: &HookContext) -> HookResult {
        Ok(())
    }
    fn on_update(&mut self, _ctx: &HookContext) -> HookResult {
        Ok(())
    }
    fn on_enable(&mut self, _ctx: &HookContext) -> HookResult {
        Ok(())
    }
    fn on_disable(&mut self, _ctx: &HookContext) -> HookResult {
        Ok(())
    }
    fn on_uninstall(&mut self, _ctx: &HookContext) -> HookResult {
        Ok(())
    }
    fn register_export_target(&self, _ctx: &HookContext) -> HookResult<Vec<ExportTarget>> {
        Ok(Vec::new())
    }
    fn on_validate(&mut self, _ctx: &HookContext) -> HookResult {
        Ok(())
    }
    fn on_build(&mut self, _ctx: &HookContext) -> HookResult {
        Ok(())
    }
    fn on_package(&mut self, _ctx: &HookContext) -> HookResult {
        Ok(())
    }
    fn on_deploy(&mut self, _ctx: &HookContext) -> HookResult {
        Ok(())
    }
    fn on_cancel(&mut self, _ctx: &HookContext) -> HookResult {
        Ok(())
    }
    fn on_runtime_initialize(&mut self, _ctx: &HookContext) -> HookResult {
        Ok(())
    }
    fn on_runtime_shutdown(&mut self, _ctx: &HookContext) -> HookResult {
        Ok(())
    }
}

/// A plain relative path (`/` separators, no `.`/`..`, not absolute).
fn inside_hook(path: &str) -> bool {
    !path.is_empty()
        && !path.starts_with('/')
        && !path.contains('\\')
        && !path.contains(':')
        && path.split('/').all(|seg| !seg.is_empty() && seg != "." && seg != "..")
}

fn simple_id(id: &str) -> bool {
    !id.is_empty() && id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
}

impl HookManifest {
    /// Parse a `hook.toml`.
    pub fn parse(text: &str) -> HookResult<Self> {
        toml::from_str(text).map_err(|e| HookError::Message(format!("hook.toml: {e}")))
    }

    /// Read `hook.toml` from a Hook folder.
    pub fn load(dir: &Path) -> HookResult<Self> {
        let path = dir.join(MANIFEST_FILE);
        let text = std::fs::read_to_string(&path)
            .map_err(|e| HookError::Message(format!("reading {}: {e}", path.display())))?;
        Self::parse(&text)
    }

    /// The identity checks every Hook (built in or installed) must pass.
    pub fn validate(&self) -> HookResult {
        if !simple_id(&self.id) {
            return Err(HookError::Message("Hook id must contain lowercase letters, digits, '-' or '_'".into()));
        }
        if self.name.trim().is_empty() {
            return Err(HookError::Message("Hook name is required".into()));
        }
        if !matches!(self.group.as_str(), "desktop" | "web" | "mobile" | "console") {
            return Err(HookError::Message(format!("unknown Hook group `{}`", self.group)));
        }
        if !matches!(self.access.as_str(), "open" | "request" | "planned") {
            return Err(HookError::Message(format!("unknown Hook access `{}`", self.access)));
        }
        if let Some(export) = &self.export {
            if !inside_hook(&export.command) {
                return Err(HookError::Message("a Hook's export command must be a program inside its folder".into()));
            }
            if export.protocol > protocol::PROTOCOL {
                return Err(HookError::Message(format!("Hook protocol {} needs a newer Kit", export.protocol)));
            }
            if let Some(b) = export.builds.iter().find(|b| !matches!(b.as_str(), "windows" | "linux" | "mac")) {
                return Err(HookError::Message(format!("unknown Kit build `{b}`")));
            }
        }
        if let Some(path) = &self.config_schema {
            if !inside_hook(path) {
                return Err(HookError::Message("config_schema must be a file inside the Hook".into()));
            }
        }
        Ok(())
    }

    /// The stricter checks for a Hook distributed as a package.
    pub fn validate_package(&self) -> HookResult {
        self.validate()?;
        if self.schema != SCHEMA {
            return Err(HookError::Message(format!("unsupported Hook manifest schema {}", self.schema)));
        }
        if self.version.trim().is_empty() || self.kit.trim().is_empty() {
            return Err(HookError::Message("Hook version and Kit compatibility are required".into()));
        }
        if self.platforms.is_empty() {
            return Err(HookError::Message("Hook must declare at least one platform".into()));
        }
        if let Some(p) = self.platforms.iter().find(|p| !matches!(p.as_str(), "linux" | "windows" | "macos")) {
            return Err(HookError::Message(format!("unknown Hook platform `{p}`")));
        }
        if let Some(a) = self.architectures.iter().find(|a| !matches!(a.as_str(), "x86_64" | "aarch64")) {
            return Err(HookError::Message(format!("unknown Hook architecture `{a}`")));
        }
        if let Some(p) = self.permissions.iter().find(|p| !PERMISSIONS.contains(&p.id())) {
            return Err(HookError::Message(format!("unknown Hook permission `{}`", p.id())));
        }
        if self.export.is_some() && !self.permissions.iter().any(|p| p.id() == "process.spawn") {
            return Err(HookError::Message("a Hook with an exporter must declare the process.spawn permission".into()));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn package() -> HookManifest {
        HookManifest {
            schema: SCHEMA,
            id: "steam".into(),
            name: "Steam".into(),
            group: "desktop".into(),
            access: "request".into(),
            version: "0.1.0".into(),
            kit: ">=0.1.3".into(),
            platforms: vec!["linux".into(), "windows".into()],
            ..Default::default()
        }
    }

    #[test]
    fn validates_a_platform_hook_manifest() {
        package().validate_package().unwrap();
    }

    #[test]
    fn rejects_invalid_ids() {
        let manifest = HookManifest { id: "../steam".into(), ..package() };
        assert!(manifest.validate().is_err());
    }

    #[test]
    fn parses_string_and_table_permissions() {
        let m = HookManifest::parse(
            "id = \"x\"\nname = \"X\"\ngroup = \"desktop\"\naccess = \"open\"\n\
             permissions = [\"project.read\", { id = \"process.spawn\", reason = \"Runs SteamPipe\" }]\n",
        )
        .unwrap();
        assert_eq!(m.permissions[0].id(), "project.read");
        assert_eq!(m.permissions[1].reason(), Some("Runs SteamPipe"));
    }

    #[test]
    fn exporters_stay_inside_the_hook_and_declare_process_spawn() {
        let export = |command: &str| HookManifest {
            export: Some(ExportCommand { command: command.into(), ..Default::default() }),
            permissions: vec![Permission::Id("process.spawn".into())],
            ..package()
        };
        export("export").validate_package().unwrap();
        export("bin/{target}/kit-hook-steam").validate_package().unwrap();
        for bad in ["../bin/sh", "/bin/sh", "bin/../../sh", "C:/x", ""] {
            assert!(export(bad).validate().is_err(), "{bad}");
        }
        let mut no_permission = export("export");
        no_permission.permissions.clear();
        assert!(no_permission.validate_package().is_err());
    }

    #[test]
    fn steam_manifest_is_a_valid_package() {
        let m = HookManifest::parse(include_str!("../../steam/hook.toml")).unwrap();
        m.validate_package().unwrap();
        assert!(m.capabilities.publishing.actions.iter().any(|a| a.mode == PublishingMode::OfficialCommand));
    }
}
