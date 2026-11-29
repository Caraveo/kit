//! Steam Hook tests. Steam is never contacted: a mock SteamCMD script stands
//! in for it, so no real build is ever uploaded.

use super::*;
use kit_hook_sdk::protocol::{CheckStatus, Event, Need, Request};
use std::collections::BTreeMap;
use std::sync::atomic::AtomicBool;

struct Fixture {
    dir: tempfile::TempDir,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        for p in ["project", "out", "user", "builds/windows/Game", "builds/linux/Game"] {
            std::fs::create_dir_all(dir.path().join(p)).unwrap();
        }
        std::fs::write(dir.path().join("builds/windows/Game/Game.exe"), b"exe").unwrap();
        std::fs::write(dir.path().join("builds/linux/Game/Game"), b"elf").unwrap();
        Self { dir }
    }

    fn request(&self, settings: serde_json::Value) -> Request {
        let p = self.dir.path();
        Request {
            protocol: 1,
            project: p.join("project"),
            title: "Game".into(),
            kit_version: "0.1.4".into(),
            settings: settings.as_object().unwrap().clone(),
            builds: BTreeMap::from([
                ("windows".to_owned(), p.join("builds/windows/Game")),
                ("linux".to_owned(), p.join("builds/linux/Game")),
            ]),
            buildable: vec!["windows".into(), "linux".into()],
            work_dir: p.to_path_buf(),
            out: p.join("out"),
            user_dir: p.join("user"),
            ..Default::default()
        }
    }

    #[cfg(unix)]
    fn steamcmd(&self, output: &str, code: i32) -> String {
        use std::os::unix::fs::PermissionsExt;
        let path = self.dir.path().join("steamcmd.sh");
        let lines: String = output.lines().map(|l| format!("echo '{l}'\n")).collect();
        // Record the arguments so tests can check nothing interactive is asked.
        let script = format!("#!/bin/sh\necho \"$@\" > \"$(dirname \"$0\")/args.txt\"\n{lines}exit {code}\n");
        std::fs::write(&path, script).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path.to_string_lossy().into_owned()
    }
}

fn settings(steamcmd: &str) -> serde_json::Value {
    serde_json::json!({
        "application": { "app_id": "480", "account": "kitbuilder", "languages": ["english"] },
        "platforms": { "targets": ["windows", "linux"], "windows_depot": "481", "linux_depot": "482" },
        "build": { "exclude": ["*.pdb"], "steamcmd": steamcmd },
    })
}

fn collect(f: impl FnOnce(Sink)) -> Vec<Event> {
    let mut events = Vec::new();
    f(&mut |e| events.push(e));
    events
}

fn check_status(events: &[Event], id: &str) -> Option<CheckStatus> {
    events.iter().find_map(|e| match e {
        Event::Check { id: i, status, .. } if i == id => Some(*status),
        _ => None,
    })
}

fn final_result(events: &[Event]) -> (bool, String, Option<String>) {
    events
        .iter()
        .rev()
        .find_map(|e| match e {
            Event::Result { ok, message, platform_build, .. } => Some((*ok, message.clone(), platform_build.clone())),
            _ => None,
        })
        .expect("a result")
}

#[test]
fn validate_reports_missing_and_invalid_configuration() {
    let f = Fixture::new();
    let r = f.request(serde_json::json!({ "application": { "branch": "default" }, "platforms": { "targets": ["windows", "mac"] } }));
    let events = collect(|out| {
        validate(&r, &AtomicBool::new(false), out, false);
    });
    assert_eq!(check_status(&events, "app-id"), Some(CheckStatus::Missing));
    assert_eq!(check_status(&events, "branch"), Some(CheckStatus::NeedsAttention), "default branch can't be set live");
    assert_eq!(check_status(&events, "windows-build"), Some(CheckStatus::Missing), "no depot id");
    assert_eq!(check_status(&events, "mac-build"), Some(CheckStatus::NeedsAttention), "not buildable here");
    assert_eq!(check_status(&events, "linux-build"), Some(CheckStatus::NotApplicable));
    assert_eq!(check_status(&events, "account"), Some(CheckStatus::Missing));
    assert_eq!(check_status(&events, "features"), Some(CheckStatus::NotApplicable), "Steam stays optional");
    assert_eq!(check_status(&events, "pricing"), Some(CheckStatus::RequiresPlatform), "never claimed as submitted");
}

#[test]
fn artwork_sizes_are_checked_against_steam_requirements() {
    let f = Fixture::new();
    let project = f.dir.path().join("project");
    std::fs::write(project.join("header.png"), images::png(920, 430)).unwrap();
    std::fs::write(project.join("small.png"), images::png(460, 174)).unwrap();
    std::fs::write(project.join("logo.jpg"), images::jpeg(1280, 400)).unwrap();
    std::fs::create_dir_all(project.join("shots")).unwrap();
    for i in 0..4 {
        std::fs::write(project.join(format!("shots/{i}.png")), images::png(1920, 1080)).unwrap();
    }
    let r = f.request(serde_json::json!({ "store": {
        "header_capsule": "header.png", "small_capsule": "small.png", "library_logo": "logo.jpg",
        "screenshots": "shots", "main_capsule": "../outside.png"
    }}));
    let events = collect(|out| store_checks(out, &r));
    assert_eq!(check_status(&events, "store-header_capsule"), Some(CheckStatus::RequiresPlatform), "matches; uploaded in Steamworks");
    assert_eq!(check_status(&events, "store-small_capsule"), Some(CheckStatus::NeedsAttention));
    assert_eq!(check_status(&events, "library-logo"), Some(CheckStatus::NeedsAttention), "must be PNG");
    assert_eq!(check_status(&events, "screenshots"), Some(CheckStatus::Missing), "4 < 5");
    assert_eq!(check_status(&events, "store-main_capsule"), Some(CheckStatus::NeedsAttention), "outside the project");
    assert_eq!(check_status(&events, "store-vertical_capsule"), Some(CheckStatus::Missing));
}

#[test]
fn package_writes_valid_steampipe_scripts_and_refuses_bad_ones() {
    let f = Fixture::new();
    let r = f.request(settings(""));
    let path = package(&r, false, &mut |_| {}).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("\"AppID\" \"480\""));
    assert!(text.contains("\"481\"") && text.contains("\"482\""));
    assert!(text.contains("\"SetLive\" \"\""), "no branch is set live by default");

    let mut s = settings("");
    s["platforms"]["linux_depot"] = "481".into();
    let err = package(&f.request(s), false, &mut |_| {}).unwrap_err();
    assert!(err.contains("same depot ID"), "{err}");

    let mut s = settings("");
    s["platforms"]["targets"] = serde_json::json!(["windows", "mac"]);
    let err = package(&f.request(s), false, &mut |_| {}).unwrap_err();
    assert!(err.contains("macOS"), "{err}");
}

#[test]
fn uploads_need_authorization() {
    let f = Fixture::new();
    let r = f.request(settings(""));
    let events = collect(|out| run_build(&r, false, &AtomicBool::new(false), out));
    assert!(events.iter().any(|e| matches!(e, Event::Need { need: Need::Authorization, .. })));
    assert!(!final_result(&events).0);
}

#[test]
fn missing_steamcmd_is_reported() {
    let f = Fixture::new();
    let mut r = f.request(settings("/nonexistent/steamcmd"));
    r.authorized = true;
    let events = collect(|out| run_build(&r, false, &AtomicBool::new(false), out));
    assert!(events.iter().any(|e| matches!(e, Event::Need { need: Need::Tool, .. })));
}

#[cfg(unix)]
#[test]
fn upload_succeeds_only_with_steams_build_id() {
    let f = Fixture::new();
    let tool = f.steamcmd(
        "Waiting for user info...OK\nBuilding depot 481...\nUploading content...\nSuccessfully finished AppID 480 build (BuildID 98765).",
        0,
    );
    let mut r = f.request(settings(&tool));
    r.authorized = true;
    let events = collect(|out| run_build(&r, false, &AtomicBool::new(false), out));
    let (ok, message, build) = final_result(&events);
    assert!(ok, "{message}");
    assert_eq!(build.as_deref(), Some("98765"));
    let args = std::fs::read_to_string(f.dir.path().join("args.txt")).unwrap();
    assert!(args.starts_with("+@NoPromptForPassword 1 +login kitbuilder +run_app_build "), "{args}");

    // Exit 0 without a build ID is not reported as an upload.
    let tool = f.steamcmd("Waiting for user info...OK\nUploading content...", 0);
    let mut r = f.request(settings(&tool));
    r.authorized = true;
    let (ok, message, build) = final_result(&collect(|out| run_build(&r, false, &AtomicBool::new(false), out)));
    assert!(!ok && build.is_none(), "{message}");
}

#[cfg(unix)]
#[test]
fn sign_in_problems_and_steam_errors_are_reported() {
    let f = Fixture::new();
    let tool = f.steamcmd("Cached credentials not found.\nFAILED (No password provided)", 5);
    let mut r = f.request(settings(&tool));
    r.authorized = true;
    let events = collect(|out| run_build(&r, false, &AtomicBool::new(false), out));
    assert!(events.iter().any(|e| matches!(e, Event::Need { need: Need::SignIn, .. })));
    assert!(!final_result(&events).0);

    let tool = f.steamcmd("Waiting for user info...OK\nERROR! Failed to get application info for app 480 (check login and subscription)", 6);
    let mut r = f.request(settings(&tool));
    r.authorized = true;
    let (ok, message, _) = final_result(&collect(|out| run_build(&r, false, &AtomicBool::new(false), out)));
    assert!(!ok && message.contains("problem"), "{message}");

    // Preview never uploads, and reports success without a build ID.
    let tool = f.steamcmd("Waiting for user info...OK\nBuilding depot 481...", 0);
    let r = f.request(settings(&tool));
    let (ok, message, build) = final_result(&collect(|out| run_build(&r, true, &AtomicBool::new(false), out)));
    assert!(ok && build.is_none() && message.contains("Nothing was uploaded"), "{message}");
    let script = std::fs::read_to_string(f.dir.path().join("out/steampipe/scripts/app_build_480.vdf")).unwrap();
    assert!(script.contains("\"Preview\" \"1\""));
}

#[cfg(unix)]
#[test]
fn validate_confirms_the_cached_sign_in() {
    let f = Fixture::new();
    let tool = f.steamcmd("Logging in user 'kitbuilder' to Steam Public...OK\nWaiting for user info...OK", 0);
    let r = f.request(settings(&tool));
    let events = collect(|out| {
        assert!(validate(&r, &AtomicBool::new(false), out, true));
    });
    assert_eq!(check_status(&events, "signed-in"), Some(CheckStatus::Ready));
    assert_eq!(check_status(&events, "steamcmd"), Some(CheckStatus::Ready));
    assert_eq!(check_status(&events, "windows-build"), Some(CheckStatus::Ready));
}
