//! Kit's Steam Hook: readiness checks, SteamPipe packaging, previews and
//! uploads through the developer's own SteamCMD. Kit hosts it through the
//! Hook Manager's staged protocol (`kit_hook_sdk::protocol`); nothing here is
//! linked into Kit.
//!
//! Honesty rules: Kit never reports a store field as submitted (store pages
//! are edited in Steamworks), never claims an upload without Steam's build
//! ID, never sets the default branch live, and never touches a password.

pub mod images;
pub mod steamcmd;
pub mod vdf;

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use kit_hook_sdk::protocol::{CheckStatus, Event, Fulfilment, Need, Request, Stage};

pub const STEAMWORKS: &str = "https://partner.steamgames.com/apps";
const UPLOADING_DOC: &str = "https://partner.steamgames.com/doc/sdk/uploading";
const ASSETS_DOC: &str = "https://partner.steamgames.com/doc/store/assets/standard";
const LIBRARY_DOC: &str = "https://partner.steamgames.com/doc/store/assets/libraryassets";

pub type Sink<'a> = &'a mut dyn FnMut(Event);

fn check(
    out: Sink,
    id: &str,
    section: &str,
    label: &str,
    status: CheckStatus,
    detail: impl Into<String>,
    fulfilment: Fulfilment,
    field: Option<&str>,
    url: Option<&str>,
) {
    out(Event::Check {
        id: id.into(),
        section: section.into(),
        label: label.into(),
        status,
        detail: detail.into(),
        fulfilment,
        field: field.map(String::from),
        url: url.map(String::from),
    });
}

fn result(out: Sink, ok: bool, message: impl Into<String>, details: impl Into<String>, build: Option<String>, url: Option<String>) {
    out(Event::Result { ok, message: message.into(), details: details.into(), platform_build: build, url });
}

/// The platforms this project wants, in Kit's names (`windows`, `linux`, `mac`).
pub fn targets(r: &Request) -> Vec<String> {
    r.list("platforms.targets")
}

fn depot_key(platform: &str) -> String {
    format!("platforms.{platform}_depot")
}

fn platform_name(p: &str) -> &str {
    match p {
        "windows" => "Windows",
        "linux" => "Linux",
        "mac" => "macOS",
        other => other,
    }
}

/// The account to use: the project's setting, or the one last signed in here.
pub fn account(r: &Request) -> String {
    let set = r.text("application.account");
    if !set.is_empty() {
        return set;
    }
    std::fs::read_to_string(r.user_dir.join("account")).map(|s| s.trim().to_owned()).unwrap_or_default()
}

/// A project-relative path from the settings, refusing anything outside it.
fn project_path(r: &Request, key: &str) -> Option<Result<PathBuf, String>> {
    let rel = r.text(key);
    if rel.is_empty() {
        return None;
    }
    if rel.contains("..") || Path::new(&rel).is_absolute() || rel.contains(':') {
        return Some(Err(format!("{rel} must be inside the project")));
    }
    Some(Ok(r.project.join(rel)))
}

/// The executable Steam's launch options should point at, per build.
pub fn executable(platform: &str, build: &Path) -> String {
    let name = build.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    match platform {
        "windows" => format!("{name}.exe"),
        "mac" => name, // the .app bundle
        _ => name,
    }
}

/// The folder a depot uploads: the build folder, or the folder holding a .app.
pub fn content_root(platform: &str, build: &Path) -> PathBuf {
    if platform == "mac" { build.parent().unwrap_or(build).to_path_buf() } else { build.to_path_buf() }
}

pub fn app_build(r: &Request, preview: bool) -> vdf::AppBuild {
    let steampipe = r.out.join("steampipe");
    let mut depots = Vec::new();
    for t in targets(r) {
        let (Some(build), id) = (r.builds.get(&t), r.text(&depot_key(&t))) else { continue };
        depots.push(vdf::Depot { id, platform: t.clone(), content_root: content_root(&t, build) });
    }
    let version = r.text("application.version");
    let mut description = r.text("application.description");
    if description.is_empty() {
        description = format!(
            "{} {} (Kit {})",
            if r.text("application.name").is_empty() { r.title.clone() } else { r.text("application.name") },
            if version.is_empty() { "build".to_owned() } else { version },
            r.kit_version
        );
    }
    let branch = r.text("application.branch");
    vdf::AppBuild {
        app_id: r.text("application.app_id"),
        description,
        build_output: steampipe.join("output"),
        preview,
        set_live: (!branch.is_empty() && r.flag("application.set_live")).then_some(branch),
        depots,
        exclusions: r.list("build.exclude"),
    }
}

// ---------------------------------------------------------------- validate

fn image_check(out: Sink, r: &Request, key: &str, label: &str, size: (u32, u32), required: bool, doc: &str) {
    let id = key.replace('.', "-");
    match project_path(r, key) {
        None => check(
            out,
            &id,
            "store",
            label,
            if required { CheckStatus::Missing } else { CheckStatus::NotApplicable },
            if required { "Choose the image so Kit can check it before you upload it in Steamworks." } else { "Optional." },
            Fulfilment::Manual,
            Some(key),
            Some(doc),
        ),
        Some(Err(e)) => check(out, &id, "store", label, CheckStatus::NeedsAttention, e, Fulfilment::Manual, Some(key), Some(doc)),
        Some(Ok(path)) => match images::info(&path) {
            None => check(
                out,
                &id,
                "store",
                label,
                CheckStatus::NeedsAttention,
                format!("{} isn't a PNG or JPEG image Kit can read.", path.display()),
                Fulfilment::Manual,
                Some(key),
                Some(doc),
            ),
            Some(i) if (i.width, i.height) == size => check(
                out,
                &id,
                "store",
                label,
                CheckStatus::RequiresPlatform,
                format!("{}×{} matches. Upload it in Steamworks → Store Page → Graphical Assets.", i.width, i.height),
                Fulfilment::Manual,
                None,
                Some(doc),
            ),
            Some(i) => check(
                out,
                &id,
                "store",
                label,
                CheckStatus::NeedsAttention,
                format!("It's {}×{}; Steam asks for {}×{}.", i.width, i.height, size.0, size.1),
                Fulfilment::Manual,
                Some(key),
                Some(doc),
            ),
        },
    }
}

fn store_checks(out: Sink, r: &Request) {
    let short = r.text("store.short_description");
    let (status, detail) = match short.chars().count() {
        0 => (CheckStatus::Missing, "Write the short description (up to 300 characters).".to_owned()),
        n if n > 300 => (CheckStatus::NeedsAttention, format!("It's {n} characters; the limit is 300.")),
        _ => (CheckStatus::RequiresPlatform, "Ready to paste into Steamworks → Store Page → Description.".to_owned()),
    };
    check(out, "short-description", "store", "Short description", status, detail, Fulfilment::Manual, Some("store.short_description"), Some(STEAMWORKS));
    let about = r.text("store.about");
    check(
        out,
        "about",
        "store",
        "About this game",
        if about.is_empty() { CheckStatus::Missing } else { CheckStatus::RequiresPlatform },
        if about.is_empty() { "Write the full description." } else { "Ready to paste into Steamworks." },
        Fulfilment::Manual,
        Some("store.about"),
        Some(STEAMWORKS),
    );
    for (key, label) in [("store.genres", "Genres"), ("store.tags", "Tags")] {
        let empty = r.list(key).is_empty();
        check(
            out,
            &key.replace('.', "-"),
            "store",
            label,
            if empty { CheckStatus::Missing } else { CheckStatus::RequiresPlatform },
            if empty { "List them here to keep them with the project." } else { "Set them in Steamworks." },
            Fulfilment::Manual,
            Some(key),
            Some(STEAMWORKS),
        );
    }
    // Screenshots: at least 5, 1920×1080 or larger, 16:9.
    match project_path(r, "store.screenshots") {
        None => check(out, "screenshots", "store", "Screenshots", CheckStatus::Missing, "Choose a folder of at least 5 screenshots.", Fulfilment::Manual, Some("store.screenshots"), Some(ASSETS_DOC)),
        Some(Err(e)) => check(out, "screenshots", "store", "Screenshots", CheckStatus::NeedsAttention, e, Fulfilment::Manual, Some("store.screenshots"), Some(ASSETS_DOC)),
        Some(Ok(dir)) => {
            let shots: Vec<images::Info> = std::fs::read_dir(&dir)
                .map(|d| d.flatten().filter_map(|e| images::info(&e.path())).collect())
                .unwrap_or_default();
            let good = shots.iter().filter(|i| i.width >= 1920 && i.height >= 1080 && i.width * 9 == i.height * 16).count();
            let (status, detail) = if shots.len() < 5 {
                (CheckStatus::Missing, format!("Found {} image(s); Steam needs at least 5.", shots.len()))
            } else if good < shots.len() {
                (CheckStatus::NeedsAttention, format!("{} of {} are smaller than 1920×1080 or not 16:9.", shots.len() - good, shots.len()))
            } else {
                (CheckStatus::RequiresPlatform, format!("{} screenshots match. Upload them in Steamworks.", shots.len()))
            };
            check(out, "screenshots", "store", "Screenshots", status, detail, Fulfilment::Manual, Some("store.screenshots"), Some(ASSETS_DOC));
        }
    }
    for (key, label, size, doc) in [
        ("store.header_capsule", "Header capsule", (920, 430), ASSETS_DOC),
        ("store.small_capsule", "Small capsule", (462, 174), ASSETS_DOC),
        ("store.main_capsule", "Main capsule", (1232, 706), ASSETS_DOC),
        ("store.vertical_capsule", "Vertical capsule", (748, 896), ASSETS_DOC),
        ("store.library_capsule", "Library capsule", (600, 900), LIBRARY_DOC),
        ("store.library_header", "Library header", (920, 430), LIBRARY_DOC),
        ("store.library_hero", "Library hero", (3840, 1240), LIBRARY_DOC),
    ] {
        image_check(out, r, key, label, size, true, doc);
    }
    // Library logo: a transparent PNG, 1280 wide and/or 720 tall.
    match project_path(r, "store.library_logo") {
        None => check(out, "library-logo", "store", "Library logo", CheckStatus::Missing, "Choose the logo PNG.", Fulfilment::Manual, Some("store.library_logo"), Some(LIBRARY_DOC)),
        Some(Err(e)) => check(out, "library-logo", "store", "Library logo", CheckStatus::NeedsAttention, e, Fulfilment::Manual, Some("store.library_logo"), Some(LIBRARY_DOC)),
        Some(Ok(p)) => {
            let (status, detail) = match images::info(&p) {
                Some(i) if i.format == images::Format::Png && (i.width == 1280 || i.height == 720) => {
                    (CheckStatus::RequiresPlatform, format!("{}×{} PNG matches. Upload it in Steamworks.", i.width, i.height))
                }
                Some(i) if i.format != images::Format::Png => (CheckStatus::NeedsAttention, "Steam asks for a PNG with a transparent background.".into()),
                Some(i) => (CheckStatus::NeedsAttention, format!("It's {}×{}; Steam asks for 1280 wide and/or 720 tall.", i.width, i.height)),
                None => (CheckStatus::NeedsAttention, "Kit can't read that image.".into()),
            };
            check(out, "library-logo", "store", "Library logo", status, detail, Fulfilment::Manual, Some("store.library_logo"), Some(LIBRARY_DOC));
        }
    }
    let controller = r.text("store.controller_support");
    check(
        out,
        "controller",
        "store",
        "Controller support",
        if controller.is_empty() { CheckStatus::NeedsAttention } else { CheckStatus::RequiresPlatform },
        if controller.is_empty() { "Choose None, Partial or Full." } else { "Declare it in Steamworks." },
        Fulfilment::Manual,
        Some("store.controller_support"),
        Some(STEAMWORKS),
    );
    for (id, label, url) in [
        ("system-requirements", "System requirements", STEAMWORKS),
        ("content-survey", "Content survey and disclosures", "https://partner.steamgames.com/doc/gettingstarted/contentsurvey"),
        ("pricing", "Pricing", "https://partner.steamgames.com/doc/store/pricing"),
        ("release-date", "Release date and Coming Soon page", "https://partner.steamgames.com/doc/store/coming_soon"),
        ("review", "Store page and build review", "https://partner.steamgames.com/doc/store/review_process"),
    ] {
        check(out, id, "store", label, CheckStatus::RequiresPlatform, "Completed in Steamworks; Kit can't submit it.", Fulfilment::Manual, None, Some(url));
    }
}

/// Readiness checks. `login` runs SteamCMD to confirm the cached sign-in.
pub fn validate(r: &Request, cancel: &AtomicBool, out: Sink, login: bool) -> bool {
    out(Event::progress("Validating Steam requirements…", None));
    let app_id = r.text("application.app_id");
    let app_ok = vdf::valid_id(&app_id);
    check(
        out,
        "app-id",
        "application",
        "Steam App ID",
        if app_id.is_empty() { CheckStatus::Missing } else if app_ok { CheckStatus::Ready } else { CheckStatus::NeedsAttention },
        if app_id.is_empty() { "Enter the App ID of your app in Steamworks." } else if app_ok { "" } else { "App IDs are digits only." },
        Fulfilment::Local,
        Some("application.app_id"),
        Some(STEAMWORKS),
    );
    let branch = r.text("application.branch");
    let set_live = r.flag("application.set_live");
    let (status, detail) = if branch.is_empty() {
        (CheckStatus::Ready, "Uploads won't change any branch; set builds live in Steamworks.".to_owned())
    } else if vdf::is_default_branch(&branch) {
        (CheckStatus::NeedsAttention, "Steam doesn't let uploads set the default branch live. Use a beta branch or Steamworks.".to_owned())
    } else if !vdf::valid_branch(&branch) {
        (CheckStatus::NeedsAttention, "Branch names use letters, digits, - _ . only.".to_owned())
    } else if set_live {
        (CheckStatus::Ready, format!("Each authorized upload sets the \"{branch}\" beta branch live."))
    } else {
        (CheckStatus::Ready, format!("\"{branch}\" is noted; uploads won't set it live (that switch is off)."))
    };
    check(out, "branch", "application", "Target branch", status, detail, Fulfilment::Local, Some("application.branch"), Some("https://partner.steamgames.com/doc/store/application/branches"));
    let langs = r.list("application.languages");
    check(
        out,
        "languages",
        "application",
        "Supported languages",
        if langs.is_empty() { CheckStatus::Missing } else { CheckStatus::RequiresPlatform },
        if langs.is_empty() { "Choose the languages your game supports.".to_owned() } else { format!("{} chosen; set the same in Steamworks.", langs.len()) },
        Fulfilment::Manual,
        Some("application.languages"),
        Some("https://partner.steamgames.com/doc/store/localization/languages"),
    );

    // Platforms: only what Kit can build here, each with its own depot.
    let wanted = targets(r);
    if wanted.is_empty() {
        check(out, "targets", "platforms", "Platforms", CheckStatus::Missing, "Choose at least one platform.", Fulfilment::Local, Some("platforms.targets"), None);
    }
    for t in ["windows", "linux", "mac"] {
        let name = platform_name(t);
        if !wanted.iter().any(|w| w == t) {
            check(out, &format!("{t}-build"), "platforms", name, CheckStatus::NotApplicable, "Not chosen.", Fulfilment::Local, Some("platforms.targets"), None);
            continue;
        }
        let buildable = r.buildable.iter().any(|b| b == t);
        let depot = r.text(&depot_key(t));
        let (status, detail) = if !buildable {
            (CheckStatus::NeedsAttention, format!("Kit can't build {name} on this computer (its player isn't installed). Untick it or install it."))
        } else if depot.is_empty() {
            (CheckStatus::Missing, format!("Enter the {name} depot ID from Steamworks → SteamPipe → Depots."))
        } else if !vdf::valid_id(&depot) || depot == app_id {
            (CheckStatus::NeedsAttention, "Depot IDs are digits only and differ from the App ID.".to_owned())
        } else {
            (CheckStatus::Ready, format!("Kit builds {name} and uploads it to depot {depot}."))
        };
        check(out, &format!("{t}-build"), "platforms", name, status, detail, Fulfilment::Local, Some(&depot_key(t)), Some("https://partner.steamgames.com/doc/store/application/depots"));
    }
    let deck = wanted.iter().any(|w| w == "linux" || w == "windows");
    check(
        out,
        "steam-deck",
        "platforms",
        "Steam Deck",
        if deck { CheckStatus::RequiresPlatform } else { CheckStatus::NotApplicable },
        if !deck {
            "Steam Deck runs Linux builds and Windows builds through Proton.".to_owned()
        } else if r.flag("platforms.deck_controller") {
            "Valve reviews Deck compatibility; you said the game plays fully with a controller.".to_owned()
        } else {
            "Valve reviews Deck compatibility; full controller support is needed for Verified.".to_owned()
        },
        Fulfilment::Manual,
        Some("platforms.deck_controller"),
        Some("https://partner.steamgames.com/doc/steamdeck/compat"),
    );

    // Build settings that must be entered in Steamworks.
    let exes: Vec<String> = wanted
        .iter()
        .map(|t| {
            let title = if r.text("application.name").is_empty() { r.title.clone() } else { r.text("application.name") };
            let safe: String = title.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
            let stem = safe.trim_matches('_').to_owned();
            let bundle = if t == "mac" { format!("{stem}.app") } else { stem };
            format!("{}: {}", platform_name(t), executable(t, Path::new(&bundle)))
        })
        .collect();
    let args = r.text("build.launch_args");
    check(
        out,
        "launch-options",
        "build",
        "Launch options",
        if wanted.is_empty() { CheckStatus::NotApplicable } else { CheckStatus::RequiresPlatform },
        format!("In Steamworks → Installation → General, add: {}{}", exes.join("; "), if args.is_empty() { String::new() } else { format!(" with arguments {args}") }),
        Fulfilment::Manual,
        Some("build.launch_args"),
        Some("https://partner.steamgames.com/doc/sdk/uploading#Launch_Options"),
    );
    let redist = r.list("build.redistributables");
    check(
        out,
        "redistributables",
        "build",
        "Redistributables",
        if redist.is_empty() { CheckStatus::NotApplicable } else { CheckStatus::RequiresPlatform },
        if redist.is_empty() { "Kit games need none.".to_owned() } else { format!("Enable {} in Steamworks → Installation → Redistributables.", redist.join(", ")) },
        Fulfilment::Manual,
        Some("build.redistributables"),
        Some("https://partner.steamgames.com/doc/sdk/uploading/redistributables"),
    );
    let bad: Vec<String> = r.list("build.exclude").into_iter().filter(|e| !vdf::valid_exclusion(e)).collect();
    check(
        out,
        "exclusions",
        "build",
        "File exclusions",
        if bad.is_empty() { CheckStatus::Ready } else { CheckStatus::NeedsAttention },
        if bad.is_empty() { String::new() } else { format!("Not simple wildcard patterns: {}", bad.join(", ")) },
        Fulfilment::Local,
        Some("build.exclude"),
        None,
    );

    // Steamworks features: configured on Steam's site.
    let features: Vec<(&str, &str)> = [
        ("achievements", "Achievements"),
        ("stats", "Stats"),
        ("cloud", "Steam Cloud"),
        ("input", "Steam Input"),
        ("overlay", "Steam Overlay"),
        ("friends", "Friends"),
        ("rich_presence", "Rich Presence"),
        ("matchmaking", "Matchmaking and Lobbies"),
        ("networking", "Steam Networking"),
        ("workshop", "Workshop"),
        ("dlc", "Downloadable content"),
        ("auth", "Player authentication"),
    ]
    .into_iter()
    .filter(|(k, _)| r.flag(&format!("steamworks.{k}")))
    .collect();
    if features.is_empty() {
        check(out, "features", "steamworks", "Steamworks features", CheckStatus::NotApplicable, "None chosen; your game doesn't need Steam to run.", Fulfilment::Local, None, None);
    }
    for (k, label) in features {
        check(
            out,
            &format!("feature-{k}"),
            "steamworks",
            label,
            CheckStatus::RequiresPlatform,
            "Configure it in Steamworks. Kit's in-game Steamworks API arrives in a later release; games keep running without Steam.",
            Fulfilment::Manual,
            Some(&format!("steamworks.{k}")),
            Some(STEAMWORKS),
        );
    }

    store_checks(out, r);

    // Publishing: the developer's SteamCMD and its saved sign-in.
    let tool = steamcmd::locate(&r.text("build.steamcmd"));
    check(
        out,
        "steamcmd",
        "publishing",
        "SteamCMD",
        if tool.is_some() { CheckStatus::Ready } else { CheckStatus::Missing },
        match &tool {
            Some(p) => p.display().to_string(),
            None if cfg!(target_os = "linux") && cfg!(target_arch = "aarch64") => {
                "Valve's Linux SteamCMD is x86 only, so it doesn't run natively on this ARM computer. Upload from an x86 Linux, Windows or Mac computer (any of them can upload every platform's depots), or set the path of an x86 SteamCMD you run under emulation.".to_owned()
            }
            None => "Install SteamCMD (Steamworks SDK → tools/ContentBuilder) or set its path in Build. It runs on Windows, macOS and x86 Linux and uploads every platform's depots.".to_owned(),
        },
        Fulfilment::OfficialApi,
        Some("build.steamcmd"),
        Some(UPLOADING_DOC),
    );
    let acct = account(r);
    let acct_ok = steamcmd::valid_account(&acct);
    check(
        out,
        "account",
        "publishing",
        "Build account",
        if acct.is_empty() { CheckStatus::Missing } else if acct_ok { CheckStatus::Ready } else { CheckStatus::NeedsAttention },
        if acct.is_empty() { "Enter the Steamworks account that uploads builds." } else if acct_ok { "" } else { "Account names use letters, digits and _ only." },
        Fulfilment::Local,
        Some("application.account"),
        Some(UPLOADING_DOC),
    );
    let mut signed_in = false;
    match (&tool, acct_ok, login) {
        (Some(tool), true, true) => {
            out(Event::progress("Connecting to Steam…", None));
            let mut state = None;
            let outcome = steamcmd::run(tool, &steamcmd::login_args(&acct, &[]), cancel, Some(Duration::from_secs(120)), |line| {
                out(Event::log(line));
                match steamcmd::classify(line) {
                    steamcmd::Line::LoggedIn => state = Some(true),
                    steamcmd::Line::NeedsSignIn => state = Some(false),
                    _ => {}
                }
            });
            signed_in = state == Some(true) && outcome.as_ref().is_ok_and(|o| !o.cancelled && !o.timed_out);
            let (status, detail) = match (&outcome, state) {
                (Err(e), _) => (CheckStatus::NeedsAttention, format!("SteamCMD couldn't start: {e}")),
                (Ok(o), _) if o.timed_out => (CheckStatus::NeedsAttention, "Steam didn't answer in time. Check your connection and try again.".to_owned()),
                (_, Some(true)) => (CheckStatus::Ready, format!("Signed in as {acct} (SteamCMD's saved login).")),
                _ => (CheckStatus::Missing, "Sign in once with Sign in… (Steam Guard may ask for a code).".to_owned()),
            };
            check(out, "signed-in", "publishing", "Steam sign-in", status, detail, Fulfilment::OfficialApi, None, Some(UPLOADING_DOC));
        }
        _ => check(
            out,
            "signed-in",
            "publishing",
            "Steam sign-in",
            CheckStatus::Missing,
            "Needs SteamCMD and a build account first.",
            Fulfilment::OfficialApi,
            None,
            Some(UPLOADING_DOC),
        ),
    }
    signed_in
}

// ---------------------------------------------------------------- stages

/// Write and validate the SteamPipe scripts for Kit's builds.
pub fn package(r: &Request, preview: bool, out: Sink) -> Result<PathBuf, String> {
    out(Event::progress("Preparing Steam depots…", None));
    let missing: Vec<String> = targets(r).into_iter().filter(|t| !r.builds.contains_key(t)).collect();
    if !missing.is_empty() {
        return Err(format!(
            "Kit didn't build {} (it isn't buildable here). Untick it in Platforms or install its player.",
            missing.iter().map(|m| platform_name(m)).collect::<Vec<_>>().join(", ")
        ));
    }
    let build = app_build(r, preview);
    let problems = build.problems();
    if !problems.is_empty() {
        return Err(problems.join("\n"));
    }
    out(Event::progress("Packaging game assets…", None));
    let scripts = r.out.join("steampipe").join("scripts");
    std::fs::create_dir_all(&scripts).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(&build.build_output).map_err(|e| e.to_string())?;
    let path = scripts.join(format!("app_build_{}.vdf", build.app_id));
    std::fs::write(&path, build.render()).map_err(|e| e.to_string())?;
    out(Event::Artifact { label: "SteamPipe app build script".into(), path: path.clone() });
    for d in &build.depots {
        out(Event::log(format!("Depot {} ({}): {}", d.id, platform_name(&d.platform), d.content_root.display())));
    }
    Ok(path)
}

/// Run SteamCMD's `run_app_build` (preview or upload) and report honestly.
pub fn run_build(r: &Request, preview: bool, cancel: &AtomicBool, out: Sink) {
    if !preview && !r.authorized {
        out(Event::Need {
            need: Need::Authorization,
            message: "Tick the authorization box in Export to upload this build.".into(),
            url: None,
        });
        return result(out, false, "Waiting for your authorization.", "", None, None);
    }
    let Some(tool) = steamcmd::locate(&r.text("build.steamcmd")) else {
        out(Event::Need { need: Need::Tool, message: "SteamCMD wasn't found.".into(), url: Some(UPLOADING_DOC.into()) });
        return result(out, false, "Install SteamCMD or set its path in Build.", "", None, Some(UPLOADING_DOC.into()));
    };
    let acct = account(r);
    if !steamcmd::valid_account(&acct) {
        return result(out, false, "Enter your Steam build account in Application.", "", None, None);
    }
    let script = match package(r, preview, out) {
        Ok(p) => p,
        Err(e) => return result(out, false, "The SteamPipe build isn't ready.", e, None, None),
    };
    out(Event::progress(if preview { "Running a SteamPipe preview…" } else { "Uploading to Steam…" }, None));
    let script_arg = script.to_string_lossy().into_owned();
    let args = steamcmd::login_args(&acct, &["+run_app_build", &script_arg]);
    let mut needs_sign_in = false;
    let mut errors: Vec<String> = Vec::new();
    let mut confirmed: Option<String> = None;
    let outcome = steamcmd::run(&tool, &args, cancel, None, |line| {
        out(Event::log(line));
        match steamcmd::classify(line) {
            steamcmd::Line::NeedsSignIn => needs_sign_in = true,
            steamcmd::Line::NoPermission(l) | steamcmd::Line::Error(l) => errors.push(l),
            steamcmd::Line::Building => out(Event::progress("Preparing Steam depots…", None)),
            steamcmd::Line::Uploading if !preview => out(Event::progress("Uploading to Steam…", None)),
            steamcmd::Line::Finished(_, build) => {
                out(Event::progress("Verifying your build…", None));
                confirmed = Some(build);
            }
            _ => {}
        }
    });
    let outcome = match outcome {
        Ok(o) => o,
        Err(e) => return result(out, false, "SteamCMD couldn't start.", e.to_string(), None, None),
    };
    if outcome.cancelled {
        return result(out, false, "Cancelled. Interrupted uploads don't resume; upload again when ready.", "", None, None);
    }
    if needs_sign_in {
        out(Event::Need {
            need: Need::SignIn,
            message: "SteamCMD needs you to sign in (or approve Steam Guard). Use Sign in…, then try again.".into(),
            url: None,
        });
        return result(out, false, "Steam sign-in needed.", errors.join("\n"), None, None);
    }
    let exited_ok = outcome.status.is_some_and(|s| s.success());
    if !errors.is_empty() || !exited_ok {
        let details = if errors.is_empty() { format!("SteamCMD exited with {:?}.", outcome.status) } else { errors.join("\n") };
        return result(out, false, "SteamCMD reported a problem. See the details and the logs in the output folder.", details, None, None);
    }
    let builds_url = format!("https://partner.steamgames.com/apps/builds/{}", r.text("application.app_id"));
    if preview {
        return result(out, true, "Preview finished. Nothing was uploaded; the manifest and logs are in the output folder.", "", None, None);
    }
    match confirmed {
        Some(build) => result(out, true, "Your Steam build is ready for review.", "", Some(build), Some(builds_url)),
        None => result(
            out,
            false,
            "SteamCMD finished without confirming a build ID. Check Steamworks → Builds before treating it as uploaded.",
            "",
            None,
            Some(builds_url),
        ),
    }
}

pub fn sign_in(r: &Request, out: Sink) {
    let Some(tool) = steamcmd::locate(&r.text("build.steamcmd")) else {
        out(Event::Need { need: Need::Tool, message: "SteamCMD wasn't found.".into(), url: Some(UPLOADING_DOC.into()) });
        return result(out, false, "Install SteamCMD or set its path in Build.", "", None, None);
    };
    let acct = account(r);
    if !steamcmd::valid_account(&acct) {
        return result(out, false, "Enter your Steam build account in Application first.", "", None, None);
    }
    out(Event::progress("Opening Steam sign-in…", None));
    match steamcmd::open_sign_in(&tool, &acct, &r.user_dir) {
        Ok(window) => {
            let _ = std::fs::create_dir_all(&r.user_dir);
            let _ = std::fs::write(r.user_dir.join("account"), &acct);
            out(Event::Need {
                need: Need::SignIn,
                message: format!(
                    "Finish signing in to {acct} in the {window} window (Steam Guard may ask for a code), then press Check readiness."
                ),
                url: None,
            });
            result(out, true, "Sign-in opened in SteamCMD. Kit never sees your password.", "", None, None)
        }
        Err(e) => result(out, false, "Couldn't open a sign-in window.", e, None, None),
    }
}

pub fn sign_out(r: &Request, cancel: &AtomicBool, out: Sink) {
    let acct = account(r);
    let _ = std::fs::remove_file(r.user_dir.join("account"));
    let Some(tool) = steamcmd::locate(&r.text("build.steamcmd")) else {
        return result(out, true, "Kit forgot the account. SteamCMD wasn't found, so its own saved login is unchanged.", "", None, None);
    };
    if !steamcmd::valid_account(&acct) {
        return result(out, true, "Kit forgot the account.", "", None, None);
    }
    out(Event::progress("Signing out of SteamCMD…", None));
    let args = steamcmd::login_args(&acct, &["+logout"]);
    let _ = steamcmd::run(&tool, &args, cancel, Some(Duration::from_secs(60)), |line| out(Event::log(line)));
    result(
        out,
        true,
        "Signed out. SteamCMD keeps its saved login in its config/config.vdf; delete that file to remove every saved account.",
        "",
        None,
        Some(UPLOADING_DOC.into()),
    )
}

/// Run one stage of the protocol.
pub fn run(stage: Stage, r: &Request, cancel: &AtomicBool, out: Sink) {
    match stage {
        Stage::Validate => {
            validate(r, cancel, out, true);
            result(out, true, "Checked. See Readiness for what's left.", "", None, None);
        }
        Stage::Package => match package(r, false, out) {
            Ok(p) => result(out, true, format!("SteamPipe scripts are ready: {}", p.display()), "", None, None),
            Err(e) => result(out, false, "The SteamPipe build isn't ready.", e, None, None),
        },
        Stage::Preview => run_build(r, true, cancel, out),
        Stage::Upload => run_build(r, false, cancel, out),
        Stage::SignIn => sign_in(r, out),
        Stage::SignOut => sign_out(r, cancel, out),
    }
}

#[cfg(test)]
mod tests;
