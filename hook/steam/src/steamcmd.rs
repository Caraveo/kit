//! The developer's own SteamCMD: finding it, running it safely (no shell, its
//! own process group, cancellable), and reading its output.
//!
//! Kit never handles a Steam password. Signing in happens in SteamCMD itself
//! (in a terminal, where Steam Guard asks for its code); afterwards SteamCMD
//! keeps its own cached login and later runs use `+login <account>` with
//! `+@NoPromptForPassword 1`, so they fail instead of asking for a password.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

/// Where SteamCMD is: the setting, `PATH`, then the usual install places.
pub fn locate(setting: &str) -> Option<PathBuf> {
    let setting = setting.trim();
    if !setting.is_empty() {
        let p = PathBuf::from(setting);
        return p.is_file().then_some(p);
    }
    let names: &[&str] = if cfg!(windows) { &["steamcmd.exe"] } else { &["steamcmd", "steamcmd.sh"] };
    if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path) {
            for n in names {
                let p = dir.join(n);
                if p.is_file() {
                    return Some(p);
                }
            }
        }
    }
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from);
    let mut candidates: Vec<PathBuf> = Vec::new();
    if cfg!(windows) {
        candidates.push(PathBuf::from(r"C:\steamcmd\steamcmd.exe"));
        if let Some(h) = &home {
            candidates.push(h.join("steamcmd").join("steamcmd.exe"));
        }
    } else {
        candidates.push(PathBuf::from("/usr/games/steamcmd"));
        if let Some(h) = &home {
            candidates.push(h.join("steamcmd").join("steamcmd.sh"));
            candidates.push(h.join(".steam").join("steamcmd").join("steamcmd.sh"));
            candidates.push(h.join("Steam").join("steamcmd.sh"));
        }
    }
    candidates.into_iter().find(|p| p.is_file())
}

/// A Steam account name SteamCMD accepts (and safe to pass anywhere).
pub fn valid_account(name: &str) -> bool {
    !name.is_empty() && name.len() <= 64 && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// What a line of SteamCMD output tells us.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Line {
    LoggedIn,
    /// Signing in needs the developer (no cached login, Steam Guard, expired).
    NeedsSignIn,
    /// The account can't do this (no rights to the app, etc).
    NoPermission(String),
    Error(String),
    Building,
    Uploading,
    /// Steam confirmed a build: (app id, build id).
    Finished(String, String),
    Other,
}

pub fn classify(line: &str) -> Line {
    let l = line.trim();
    let lower = l.to_ascii_lowercase();
    if let Some(found) = finished(l) {
        return found;
    }
    if lower.contains("waiting for user info...ok") || lower.contains("logged in ok") {
        return Line::LoggedIn;
    }
    if lower.contains("cached credentials not found")
        || lower.contains("nopromptforpassword")
        || lower.contains("password:")
        || lower.contains("steam guard")
        || lower.contains("two-factor")
        || lower.contains("login failure")
        || lower.contains("invalid password")
        || lower.contains("expired")
    {
        return Line::NeedsSignIn;
    }
    if lower.contains("access denied") || lower.contains("no subscription") || lower.contains("check login and subscription") {
        return Line::NoPermission(l.to_owned());
    }
    if lower.starts_with("error!") || lower.contains(" error!") || lower.starts_with("error:") {
        return Line::Error(l.to_owned());
    }
    if lower.contains("building depot") || lower.contains("scanning content") {
        return Line::Building;
    }
    if lower.contains("uploading content") || lower.contains("uploaded ") {
        return Line::Uploading;
    }
    Line::Other
}

/// `Successfully finished AppID 480 build (BuildID 12345).`
fn finished(l: &str) -> Option<Line> {
    let lower = l.to_ascii_lowercase();
    let i = lower.find("successfully finished appid ")?;
    let rest = &l[i + "successfully finished appid ".len()..];
    let app: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    let b = rest.to_ascii_lowercase().find("buildid ")?;
    let build: String = rest[b + "buildid ".len()..].chars().take_while(|c| c.is_ascii_digit()).collect();
    (!app.is_empty() && !build.is_empty()).then_some(Line::Finished(app, build))
}

pub struct Outcome {
    pub status: Option<std::process::ExitStatus>,
    pub cancelled: bool,
    pub timed_out: bool,
}

fn kill_group(child: &mut Child) {
    #[cfg(unix)]
    unsafe {
        libc::kill(-(child.id() as libc::pid_t), libc::SIGKILL);
    }
    #[cfg(windows)]
    {
        let _ = Command::new("taskkill")
            .args(["/T", "/F", "/PID", &child.id().to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    let _ = child.kill();
}

/// Run SteamCMD with `args`, calling `on_line` for each output line. Stops
/// (with everything SteamCMD started) when `cancel` is set or after `timeout`.
pub fn run(
    steamcmd: &Path,
    args: &[String],
    cancel: &AtomicBool,
    timeout: Option<Duration>,
    mut on_line: impl FnMut(&str),
) -> std::io::Result<Outcome> {
    let mut command = Command::new(steamcmd);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let mut child = command
        .args(args)
        .current_dir(steamcmd.parent().unwrap_or(Path::new(".")))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let (tx, rx) = channel::<String>();
    for stream in [child.stdout.take().map(|s| Box::new(s) as Box<dyn std::io::Read + Send>), child.stderr.take().map(|s| Box::new(s) as Box<dyn std::io::Read + Send>)].into_iter().flatten() {
        let tx = tx.clone();
        std::thread::spawn(move || {
            // SteamCMD sometimes ends progress lines with \r only.
            let mut reader = BufReader::new(stream);
            let mut buf = Vec::new();
            loop {
                buf.clear();
                match reader.read_until(b'\n', &mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        for part in String::from_utf8_lossy(&buf).split('\r') {
                            let part = part.trim_end();
                            if !part.is_empty() {
                                let _ = tx.send(part.to_owned());
                            }
                        }
                    }
                }
            }
        });
    }
    drop(tx);
    let started = Instant::now();
    let mut outcome = Outcome { status: None, cancelled: false, timed_out: false };
    loop {
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(line) => on_line(&line),
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
        }
        if cancel.load(Ordering::SeqCst) {
            outcome.cancelled = true;
            kill_group(&mut child);
            break;
        }
        if timeout.is_some_and(|t| started.elapsed() > t) {
            outcome.timed_out = true;
            kill_group(&mut child);
            break;
        }
    }
    // Drain what's left after a kill without waiting on orphans.
    while let Ok(line) = rx.recv_timeout(Duration::from_millis(50)) {
        on_line(&line);
    }
    outcome.status = child.wait().ok();
    Ok(outcome)
}

/// The arguments for a non-interactive SteamCMD run as `account`.
pub fn login_args(account: &str, then: &[&str]) -> Vec<String> {
    let mut a = vec!["+@NoPromptForPassword".to_owned(), "1".to_owned(), "+login".to_owned(), account.to_owned()];
    a.extend(then.iter().map(|s| s.to_string()));
    a.push("+quit".to_owned());
    a
}

/// Open SteamCMD's own sign-in in a terminal window, detached from Kit (its
/// own process group, no pipes), so Steam Guard and the password stay
/// between the developer and Steam.
pub fn open_sign_in(steamcmd: &Path, account: &str, user_dir: &Path) -> Result<String, String> {
    if !valid_account(account) {
        return Err("The Steam account name can only use letters, digits and _.".into());
    }
    let program = steamcmd.to_string_lossy().into_owned();
    let args = ["+login", account, "+quit"];
    let detach = |c: &mut Command| {
        c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            c.process_group(0);
        }
    };
    if cfg!(target_os = "macos") {
        // Terminal runs a .command file; every value in it is validated or quoted.
        let script = user_dir.join("steam-sign-in.command");
        let quoted = format!("'{}'", program.replace('\'', "'\\''"));
        let text = format!("#!/bin/sh\n{quoted} +login {account} +quit\necho\necho 'You can close this window.'\n");
        std::fs::create_dir_all(user_dir).map_err(|e| e.to_string())?;
        std::fs::write(&script, text).map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700));
        }
        let mut c = Command::new("open");
        c.args(["-a", "Terminal"]).arg(&script);
        detach(&mut c);
        c.spawn().map_err(|e| format!("couldn't open Terminal: {e}"))?;
        return Ok("Terminal".into());
    }
    if cfg!(windows) {
        let mut c = Command::new("cmd");
        c.args(["/C", "start", "Steam sign-in"]).arg(&program).args(args);
        detach(&mut c);
        c.spawn().map_err(|e| format!("couldn't open a console: {e}"))?;
        return Ok("console".into());
    }
    let mut terminals: Vec<(String, Vec<String>)> = Vec::new();
    if let Ok(t) = std::env::var("TERMINAL") {
        if !t.trim().is_empty() && !t.contains(' ') {
            terminals.push((t, vec!["-e".into()]));
        }
    }
    for (t, flag) in [
        ("gnome-terminal", "--"),
        ("konsole", "-e"),
        ("xfce4-terminal", "-x"),
        ("kitty", ""),
        ("alacritty", "-e"),
        ("foot", ""),
        ("wezterm", "start"),
        ("xterm", "-e"),
    ] {
        terminals.push((t.into(), if flag.is_empty() { vec![] } else { vec![flag.into()] }));
    }
    for (terminal, flag) in terminals {
        let mut c = Command::new(&terminal);
        c.args(&flag).arg(&program).args(args);
        detach(&mut c);
        if c.spawn().is_ok() {
            return Ok(terminal);
        }
    }
    Err(format!("No terminal app was found. Run this yourself, then check readiness again:\n{program} +login {account} +quit"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_steamcmd_output() {
        assert_eq!(classify("Logging in user 'kitdev' to Steam Public...OK"), Line::Other);
        assert_eq!(classify("Waiting for user info...OK"), Line::LoggedIn);
        assert_eq!(classify("Cached credentials not found."), Line::NeedsSignIn);
        assert_eq!(classify("Login Failure: Account Login Denied Failed"), Line::NeedsSignIn);
        assert_eq!(classify("This computer has not been authenticated for your account using Steam Guard."), Line::NeedsSignIn);
        assert!(matches!(classify("ERROR! Failed to get application info for app 480 (check login and subscription)"), Line::NoPermission(_)));
        assert!(matches!(classify("ERROR! Failed 'DepotBuild for scriptname.vdf' - status = 6."), Line::Error(_)));
        assert_eq!(classify("Building depot 481..."), Line::Building);
        assert_eq!(classify("Uploading content..."), Line::Uploading);
        assert_eq!(
            classify("Successfully finished AppID 480 build (BuildID 1234567)."),
            Line::Finished("480".into(), "1234567".into())
        );
    }

    #[test]
    fn accounts_are_restricted_to_safe_names() {
        assert!(valid_account("kit_builder2"));
        assert!(!valid_account("kit builder"));
        assert!(!valid_account("x;rm -rf"));
        assert!(!valid_account(""));
    }

    #[test]
    fn non_interactive_logins_never_prompt() {
        let a = login_args("kit", &["+run_app_build", "/tmp/app.vdf"]);
        assert_eq!(a[..4], ["+@NoPromptForPassword", "1", "+login", "kit"]);
        assert_eq!(a.last().unwrap(), "+quit");
    }

    #[cfg(unix)]
    #[test]
    fn cancelling_stops_steamcmd_and_its_children() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let fake = dir.path().join("steamcmd.sh");
        std::fs::write(&fake, "#!/bin/sh\necho 'Building depot 481...'\nsleep 30 &\nwait\n").unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let cancel = AtomicBool::new(false);
        let t = Instant::now();
        let mut lines = Vec::new();
        let out = run(&fake, &[], &cancel, Some(Duration::from_millis(400)), |l| lines.push(l.to_owned())).unwrap();
        assert!(out.timed_out);
        assert!(t.elapsed() < Duration::from_secs(5));
        assert_eq!(lines, ["Building depot 481..."]);
    }
}
