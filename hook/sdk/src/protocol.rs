//! The staged export protocol (`[export] protocol = 1`).
//!
//! Kit runs `<program> <stage> --request <request.json>` in an isolated
//! working folder and reads one JSON [`Event`] per line from its standard
//! output. Anything else the program prints is kept as a log line. The
//! program must never print credentials; Kit also redacts known secrets
//! before showing or mirroring logs ([`redact`]).
//!
//! Stages never decide on their own to publish: an upload only runs when the
//! request says the developer authorized it ([`Request::authorized`]), and a
//! Hook that needs that (or a platform sign-in) answers with
//! [`Event::Need`] instead of continuing.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::PathBuf;

/// The protocol version this SDK speaks.
pub const PROTOCOL: u32 = 1;

/// What Kit asks the Hook to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Stage {
    /// Check tools, sign-in and settings; report readiness [`Event::Check`]s.
    Validate,
    /// Turn Kit's builds into the platform's package layout (no network).
    Package,
    /// Run the platform's own dry run (e.g. SteamPipe preview) without uploading.
    Preview,
    /// Upload. Requires [`Request::authorized`].
    Upload,
    /// Start the platform's own sign-in (the Hook never sees passwords).
    SignIn,
    /// Forget the platform sign-in.
    SignOut,
}

impl Stage {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Validate => "validate",
            Self::Package => "package",
            Self::Preview => "preview",
            Self::Upload => "upload",
            Self::SignIn => "sign-in",
            Self::SignOut => "sign-out",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        [Self::Validate, Self::Package, Self::Preview, Self::Upload, Self::SignIn, Self::SignOut]
            .into_iter()
            .find(|st| st.as_str() == s)
    }
}

/// The request file Kit writes for each stage.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Request {
    pub protocol: u32,
    /// The project folder (read only for the Hook; exports work on builds).
    pub project: PathBuf,
    pub title: String,
    /// The project's version, when it has one.
    pub version: String,
    pub kit_version: String,
    pub build_id: String,
    pub kit_dir: PathBuf,
    /// The Hook's settings for this project (`hooks.settings.toml`, its table).
    pub settings: serde_json::Map<String, serde_json::Value>,
    /// Kit's finished builds by platform (`windows`, `linux`, `mac`): snapshot
    /// folders the developer's ongoing edits can't change.
    pub builds: BTreeMap<String, PathBuf>,
    /// Platforms Kit can build on this machine (for honest readiness checks).
    pub buildable: Vec<String>,
    /// A private folder for this job; outputs go to `out`.
    pub work_dir: PathBuf,
    pub out: PathBuf,
    /// Per-user data for this Hook (outside every project), e.g. a username.
    pub user_dir: PathBuf,
    /// The developer explicitly authorized this upload in Kit.
    pub authorized: bool,
}

impl Request {
    /// A setting by `section.field` key.
    pub fn setting(&self, key: &str) -> Option<&serde_json::Value> {
        let (section, field) = key.split_once('.')?;
        self.settings.get(section)?.as_object()?.get(field)
    }

    pub fn text(&self, key: &str) -> String {
        match self.setting(key) {
            Some(serde_json::Value::String(s)) => s.trim().to_owned(),
            Some(serde_json::Value::Number(n)) => n.to_string(),
            _ => String::new(),
        }
    }

    pub fn flag(&self, key: &str) -> bool {
        self.setting(key).and_then(serde_json::Value::as_bool).unwrap_or(false)
    }

    pub fn list(&self, key: &str) -> Vec<String> {
        match self.setting(key) {
            Some(serde_json::Value::Array(a)) => {
                a.iter().filter_map(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect()
            }
            Some(serde_json::Value::String(s)) => {
                s.lines().map(str::trim).filter(|l| !l.is_empty()).map(String::from).collect()
            }
            _ => Vec::new(),
        }
    }

    pub fn load(path: &std::path::Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("reading {}: {e}", path.display()))?;
        serde_json::from_str(&text).map_err(|e| format!("request: {e}"))
    }
}

/// Readiness of one requirement.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CheckStatus {
    Ready,
    NeedsAttention,
    Missing,
    /// Can only be completed on the platform's own site (e.g. Steamworks).
    RequiresPlatform,
    NotApplicable,
}

impl CheckStatus {
    pub fn label(self, platform_site: &str) -> String {
        match self {
            Self::Ready => "Ready".into(),
            Self::NeedsAttention => "Needs attention".into(),
            Self::Missing => "Missing".into(),
            Self::RequiresPlatform => format!("Requires {platform_site}"),
            Self::NotApplicable => "Not applicable".into(),
        }
    }

    /// Does this block packaging or uploading?
    pub fn blocks(self) -> bool {
        matches!(self, Self::Missing | Self::NeedsAttention)
    }
}

/// How a requirement gets done.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Fulfilment {
    /// Configured in Kit and used locally.
    Local,
    /// Sent through an official platform API or tool.
    OfficialApi,
    /// Completed by hand on the platform's partner site.
    Manual,
}

/// Why Kit must pause a stage.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Need {
    /// The developer must sign in with the platform's own tool.
    SignIn,
    /// The developer must authorize the upload in Kit.
    Authorization,
    /// A developer-supplied tool (SDK, command-line tool) is missing.
    Tool,
}

/// One line of Hook output.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum Event {
    Progress {
        message: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fraction: Option<f32>,
    },
    Log {
        line: String,
    },
    Check {
        id: String,
        section: String,
        label: String,
        status: CheckStatus,
        #[serde(default)]
        detail: String,
        #[serde(default = "local")]
        fulfilment: Fulfilment,
        /// The settings field (`section.field`) that fixes it, if any.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        field: Option<String>,
        /// Where to do it by hand (official docs or partner site).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        url: Option<String>,
    },
    Artifact {
        label: String,
        path: PathBuf,
    },
    Need {
        need: Need,
        message: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        url: Option<String>,
    },
    Result {
        ok: bool,
        message: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        details: String,
        /// The platform's own build identifier, only when the platform confirmed it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        platform_build: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        url: Option<String>,
    },
}

fn local() -> Fulfilment {
    Fulfilment::Local
}

impl Event {
    /// Write the event as one JSON line on standard output.
    pub fn emit(&self) {
        let mut out = std::io::stdout().lock();
        let _ = serde_json::to_writer(&mut out, self);
        let _ = out.write_all(b"\n");
        let _ = out.flush();
    }

    /// Parse a line; plain text becomes a [`Event::Log`].
    pub fn parse(line: &str) -> Self {
        let t = line.trim();
        if t.starts_with('{') {
            if let Ok(e) = serde_json::from_str(t) {
                return e;
            }
        }
        Self::Log { line: line.trim_end().to_owned() }
    }

    pub fn progress(message: impl Into<String>, fraction: Option<f32>) -> Self {
        Self::Progress { message: message.into(), fraction }
    }

    pub fn log(line: impl Into<String>) -> Self {
        Self::Log { line: line.into() }
    }
}

/// Replace every occurrence of `secrets` (and anything that looks like a
/// password/token assignment) with `***`.
pub fn redact(line: &str, secrets: &[&str]) -> String {
    let mut out = line.to_owned();
    for s in secrets.iter().filter(|s| s.len() >= 4) {
        out = out.replace(s, "***");
    }
    let lower = out.to_ascii_lowercase();
    for key in ["password", "passwd", "token", "secret", "authcode", "auth_code", "guard code"] {
        if let Some(i) = lower.find(key) {
            let rest = &out[i + key.len()..];
            if let Some(j) = rest.find(['=', ':']) {
                let cut = i + key.len() + j + 1;
                return format!("{} ***", out[..cut].trim_end());
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_round_trip_and_plain_text_is_a_log() {
        let e = Event::Check {
            id: "app-id".into(),
            section: "application".into(),
            label: "Steam App ID".into(),
            status: CheckStatus::Missing,
            detail: "Enter your App ID".into(),
            fulfilment: Fulfilment::Local,
            field: Some("application.app_id".into()),
            url: None,
        };
        let line = serde_json::to_string(&e).unwrap();
        assert!(line.contains("\"type\":\"check\""));
        assert_eq!(Event::parse(&line), e);
        assert_eq!(Event::parse("Loading Steam API...OK"), Event::log("Loading Steam API...OK"));
    }

    #[test]
    fn stages_parse() {
        assert_eq!(Stage::parse("sign-in"), Some(Stage::SignIn));
        assert_eq!(Stage::parse("publish-live"), None);
    }

    #[test]
    fn redacts_secrets() {
        assert_eq!(redact("login kitdev hunter22", &["hunter22"]), "login kitdev ***");
        assert_eq!(redact("password: hunter22", &[]), "password: ***");
        assert_eq!(redact("Uploading content...", &[]), "Uploading content...");
    }

    #[test]
    fn request_settings_by_key() {
        let r: Request = serde_json::from_str(
            r#"{"settings":{"application":{"app_id":"480","languages":["english"]},"build":{"debug":true}}}"#,
        )
        .unwrap();
        assert_eq!(r.text("application.app_id"), "480");
        assert_eq!(r.list("application.languages"), ["english"]);
        assert!(r.flag("build.debug"));
        assert_eq!(r.text("missing.key"), "");
    }
}
