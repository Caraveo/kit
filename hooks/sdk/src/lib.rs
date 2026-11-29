//! The stable contract for Kit platform Hooks.
//!
//! Hooks are platform integrations, not engine Modules and not Circuits. A
//! Hook may contribute editor workflows and export targets, but exported games
//! only receive explicitly enabled runtime capabilities.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const SCHEMA: u32 = 1;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HookManifest {
    pub schema: u32,
    pub id: String,
    pub name: String,
    pub version: String,
    pub kit: String,
    pub platforms: Vec<String>,
    pub dependencies: Vec<Dependency>,
    pub permissions: Vec<Permission>,
    pub export: ExportCapabilities,
    pub authentication: AuthenticationCapabilities,
    pub runtime: RuntimeCapabilities,
    pub publishing: PublishingCapabilities,
    pub editor: EditorContributions,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Dependency {
    pub id: String,
    pub version: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Permission {
    pub id: String,
    pub reason: String,
    #[serde(default)]
    pub sensitive: bool,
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

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct EditorContributions {
    pub workspaces: Vec<String>,
    pub panels: Vec<String>,
    pub asset_templates: Vec<String>,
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

impl HookManifest {
    pub fn validate(&self) -> HookResult {
        if self.schema != SCHEMA {
            return Err(HookError::Message(format!("unsupported Hook manifest schema {}", self.schema)));
        }
        if self.id.is_empty()
            || !self.id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
        {
            return Err(HookError::Message("Hook id must contain lowercase letters, digits, '-' or '_'".into()));
        }
        if self.name.trim().is_empty() || self.version.trim().is_empty() || self.kit.trim().is_empty() {
            return Err(HookError::Message("Hook name, version and Kit compatibility are required".into()));
        }
        if self.platforms.is_empty() {
            return Err(HookError::Message("Hook must declare at least one platform".into()));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_a_platform_hook_manifest() {
        let manifest = HookManifest {
            schema: SCHEMA,
            id: "steam".into(),
            name: "Steam".into(),
            version: "0.1.0".into(),
            kit: ">=0.1.3".into(),
            platforms: vec!["linux".into(), "windows".into()],
            ..Default::default()
        };
        manifest.validate().unwrap();
    }

    #[test]
    fn rejects_invalid_ids() {
        let manifest = HookManifest {
            schema: SCHEMA,
            id: "../steam".into(),
            name: "Steam".into(),
            version: "0.1.0".into(),
            kit: ">=0.1.3".into(),
            platforms: vec!["linux".into()],
            ..Default::default()
        };
        assert!(manifest.validate().is_err());
    }
}
