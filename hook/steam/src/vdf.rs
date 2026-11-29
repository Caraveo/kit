//! SteamPipe build scripts (Valve KeyValues / VDF), generated from Kit's
//! builds and validated before SteamCMD ever sees them.
//!
//! Keys follow https://partner.steamgames.com/doc/sdk/uploading: an
//! `AppBuild` with `AppID`, `Desc`, `ContentRoot`, `BuildOutput`, `Preview`,
//! `SetLive` and inline `Depots`, each with its own `ContentRoot`,
//! `FileMapping` (`LocalPath`, `DepotPath`, `Recursive`) and `FileExclusion`s.

use std::collections::BTreeMap;
use std::fmt::Write;
use std::path::{Path, PathBuf};

/// One depot: a platform's build folder uploaded as-is.
#[derive(Clone, Debug, PartialEq)]
pub struct Depot {
    pub id: String,
    pub platform: String,
    pub content_root: PathBuf,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AppBuild {
    pub app_id: String,
    pub description: String,
    pub build_output: PathBuf,
    /// SteamPipe preview: logs and a manifest only, nothing uploaded.
    pub preview: bool,
    /// A beta branch to set live; never the default branch.
    pub set_live: Option<String>,
    pub depots: Vec<Depot>,
    pub exclusions: Vec<String>,
}

/// Escape a KeyValues string (quotes and backslashes).
pub fn quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' | '\r' | '\t' => out.push(' '),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn path_str(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

/// Branch names Steam won't let an upload set live (the public branch).
pub fn is_default_branch(branch: &str) -> bool {
    matches!(branch.trim().to_ascii_lowercase().as_str(), "default" | "public")
}

pub fn valid_branch(branch: &str) -> bool {
    !branch.is_empty()
        && branch.len() <= 64
        && branch.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.')
}

pub fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 10 && id.chars().all(|c| c.is_ascii_digit()) && id != "0"
}

/// A wildcard pattern safe to hand to SteamPipe (no paths outside the root).
pub fn valid_exclusion(p: &str) -> bool {
    !p.is_empty() && !p.contains("..") && !p.starts_with('/') && !p.contains(':') && !p.contains('"')
}

impl AppBuild {
    /// Problems that must be fixed before SteamCMD runs.
    pub fn problems(&self) -> Vec<String> {
        let mut out = Vec::new();
        if !valid_id(&self.app_id) {
            out.push(format!("The App ID \"{}\" isn't a Steam App ID (digits only).", self.app_id));
        }
        if self.depots.is_empty() {
            out.push("There are no depots to upload: choose at least one platform with a depot ID.".into());
        }
        let mut seen = BTreeMap::new();
        for d in &self.depots {
            if !valid_id(&d.id) {
                out.push(format!("The {} depot ID \"{}\" isn't a depot ID (digits only).", d.platform, d.id));
            }
            if d.id == self.app_id {
                out.push(format!("The {} depot ID is the App ID; depots have their own IDs.", d.platform));
            }
            if let Some(other) = seen.insert(d.id.clone(), d.platform.clone()) {
                out.push(format!("{other} and {} use the same depot ID {}.", d.platform, d.id));
            }
            match std::fs::read_dir(&d.content_root).map(|mut e| e.next().is_some()) {
                Ok(true) => {}
                Ok(false) => out.push(format!("The {} build folder is empty.", d.platform)),
                Err(_) => out.push(format!("The {} build folder is missing ({}).", d.platform, d.content_root.display())),
            }
        }
        if let Some(branch) = &self.set_live {
            if is_default_branch(branch) {
                out.push("Steam doesn't let uploads set the default branch live; do that in Steamworks.".into());
            } else if !valid_branch(branch) {
                out.push(format!("\"{branch}\" isn't a valid branch name (letters, digits, - _ .)."));
            }
        }
        for e in &self.exclusions {
            if !valid_exclusion(e) {
                out.push(format!("The exclusion \"{e}\" isn't a simple wildcard pattern."));
            }
        }
        out
    }

    /// The `app_build_<appid>.vdf` text, with every depot inline.
    pub fn render(&self) -> String {
        let mut s = String::new();
        let _ = writeln!(s, "\"AppBuild\"\n{{");
        let _ = writeln!(s, "\t\"AppID\" {}", quote(&self.app_id));
        let _ = writeln!(s, "\t\"Desc\" {}", quote(&self.description));
        let _ = writeln!(s, "\t\"BuildOutput\" {}", quote(&path_str(&self.build_output)));
        let _ = writeln!(s, "\t\"Preview\" {}", quote(if self.preview { "1" } else { "0" }));
        let live = self.set_live.as_deref().filter(|b| !self.preview && !is_default_branch(b)).unwrap_or("");
        let _ = writeln!(s, "\t\"SetLive\" {}", quote(live));
        let _ = writeln!(s, "\t\"Depots\"\n\t{{");
        for d in &self.depots {
            let _ = writeln!(s, "\t\t{}\n\t\t{{", quote(&d.id));
            let _ = writeln!(s, "\t\t\t\"ContentRoot\" {}", quote(&path_str(&d.content_root)));
            let _ = writeln!(s, "\t\t\t\"FileMapping\"\n\t\t\t{{");
            let _ = writeln!(s, "\t\t\t\t\"LocalPath\" \"*\"");
            let _ = writeln!(s, "\t\t\t\t\"DepotPath\" \".\"");
            let _ = writeln!(s, "\t\t\t\t\"Recursive\" \"1\"");
            let _ = writeln!(s, "\t\t\t}}");
            for e in self.exclusions.iter().filter(|e| valid_exclusion(e)) {
                let _ = writeln!(s, "\t\t\t\"FileExclusion\" {}", quote(e));
            }
            let _ = writeln!(s, "\t\t}}");
        }
        let _ = writeln!(s, "\t}}\n}}");
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build(dir: &Path) -> AppBuild {
        let win = dir.join("windows");
        std::fs::create_dir_all(&win).unwrap();
        std::fs::write(win.join("Game.exe"), b"x").unwrap();
        AppBuild {
            app_id: "480".into(),
            description: "Kit 0.1.4 \"test\"".into(),
            build_output: dir.join("output"),
            preview: false,
            set_live: Some("testing".into()),
            depots: vec![Depot { id: "481".into(), platform: "windows".into(), content_root: win }],
            exclusions: vec!["*.pdb".into()],
        }
    }

    #[test]
    fn renders_documented_keys_with_escaping() {
        let dir = tempfile::tempdir().unwrap();
        let b = build(dir.path());
        assert!(b.problems().is_empty(), "{:?}", b.problems());
        let text = b.render();
        for key in ["\"AppBuild\"", "\"AppID\" \"480\"", "\"Preview\" \"0\"", "\"SetLive\" \"testing\"", "\"481\"", "\"LocalPath\" \"*\"", "\"Recursive\" \"1\"", "\"FileExclusion\" \"*.pdb\""] {
            assert!(text.contains(key), "missing {key}:\n{text}");
        }
        assert!(text.contains("\\\"test\\\""), "quotes escaped");
        assert_eq!(text.matches('{').count(), text.matches('}').count());
    }

    #[test]
    fn preview_never_sets_a_branch_live() {
        let dir = tempfile::tempdir().unwrap();
        let b = AppBuild { preview: true, ..build(dir.path()) };
        let text = b.render();
        assert!(text.contains("\"Preview\" \"1\""));
        assert!(text.contains("\"SetLive\" \"\""));
    }

    #[test]
    fn rejects_bad_ids_default_branch_duplicates_and_empty_builds() {
        let dir = tempfile::tempdir().unwrap();
        let mut b = build(dir.path());
        b.app_id = "48a".into();
        b.set_live = Some("default".into());
        let empty = dir.path().join("linux");
        std::fs::create_dir_all(&empty).unwrap();
        b.depots.push(Depot { id: "481".into(), platform: "linux".into(), content_root: empty });
        b.exclusions.push("../secret".into());
        let p = b.problems().join("\n");
        assert!(p.contains("isn't a Steam App ID"), "{p}");
        assert!(p.contains("default branch"), "{p}");
        assert!(p.contains("same depot ID"), "{p}");
        assert!(p.contains("linux build folder is empty"), "{p}");
        assert!(p.contains("../secret"), "{p}");
        assert!(!b.render().contains("../secret"), "unsafe exclusions are never written");
    }
}
