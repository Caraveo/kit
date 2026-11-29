//! The Hook Manager's host side in the editor: everything a staged Hook
//! (`[export] protocol = 1`) uses, so platform Hooks bring no editor code.
//!
//! - Per-project settings in `hooks.settings.toml` (one table per Hook),
//!   written atomically, drawn natively from the Hook's config schema.
//! - A readiness dashboard from the Hook's `validate` checks.
//! - Background jobs: Kit builds the platforms the Hook needs from a snapshot
//!   of the project (so editing can continue), then runs the Hook stage in an
//!   isolated folder and streams its events. Cancelling closes the Hook's
//!   standard input (its signal to stop its own tools) and kills it after a
//!   grace period; closing Kit closes that pipe too.
//! - Job history per Hook that survives restarts (jobs cut short by Kit
//!   closing are marked interrupted, never resumed), stage recovery (preview
//!   and upload reuse the latest matching package), and optional mirroring of
//!   status and redacted logs to the Circuit API, which can also request
//!   cancellation.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use egui::{Color32, CornerRadius, Frame, Margin, RichText, Stroke};
use kit_hook_sdk::protocol::{self, CheckStatus, Event, Fulfilment, Need, Request, Stage};
use kit_hook_sdk::schema::{self, ConfigSchema, Field, FieldType};
use serde::{Deserialize, Serialize};

use crate::export::Platform;
use crate::hooks::External;
use crate::state::Editor;
use crate::theme::*;

/// Per-project Hook settings, one table per Hook id.
pub const SETTINGS_FILE: &str = "hooks.settings.toml";
const LOG_KEEP: usize = 400;
const HISTORY_KEEP: usize = 30;
#[cfg(not(test))]
const CANCEL_GRACE: Duration = Duration::from_secs(5);
#[cfg(test)]
const CANCEL_GRACE: Duration = Duration::from_millis(300);

/// Tests keep job records out of the real Kit settings folder.
#[cfg(test)]
static TEST_ROOT: std::sync::Mutex<Option<PathBuf>> = std::sync::Mutex::new(None);
/// Held for a whole test that uses `TEST_ROOT`, so such tests don't overlap.
#[cfg(test)]
static TEST_SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn kit_dir() -> Option<PathBuf> {
    #[cfg(test)]
    if let Some(root) = TEST_ROOT.lock().unwrap().clone() {
        return Some(root);
    }
    crate::export::config_dir()
}

// ---------------------------------------------------------------- settings

pub fn load_settings(project: &Path, hook: &str) -> toml::Table {
    std::fs::read_to_string(project.join(SETTINGS_FILE))
        .ok()
        .and_then(|t| t.parse::<toml::Table>().ok())
        .and_then(|mut all| all.remove(hook))
        .and_then(|v| v.as_table().cloned())
        .unwrap_or_default()
}

/// Save one Hook's table, keeping every other Hook's settings untouched.
pub fn save_settings(project: &Path, hook: &str, table: &toml::Table) -> Result<()> {
    let path = project.join(SETTINGS_FILE);
    let mut all = match std::fs::read_to_string(&path) {
        Ok(text) => text.parse::<toml::Table>().with_context(|| format!("{} is not valid TOML", path.display()))?,
        Err(_) => toml::Table::new(),
    };
    all.insert(hook.to_owned(), toml::Value::Table(table.clone()));
    let text = format!(
        "# Platform Hook settings for this project (Export → <platform>). No credentials belong here.\n{}",
        toml::to_string_pretty(&all)?
    );
    let partial = path.with_extension("toml.partial");
    std::fs::write(&partial, text)?;
    std::fs::rename(&partial, &path)?;
    Ok(())
}

pub fn load_schema(external: &External) -> Option<ConfigSchema> {
    let path = external.config_schema.as_ref()?;
    match std::fs::read_to_string(path).map_err(|e| e.to_string()).and_then(|t| ConfigSchema::parse(&t)) {
        Ok(s) => Some(s),
        Err(e) => {
            log::warn!("{}: {e}", path.display());
            None
        }
    }
}

fn get<'a>(t: &'a toml::Table, key: &str) -> Option<&'a toml::Value> {
    let (s, f) = key.split_once('.')?;
    t.get(s)?.as_table()?.get(f)
}

fn set(t: &mut toml::Table, key: &str, v: Option<toml::Value>) {
    let Some((s, f)) = key.split_once('.') else { return };
    let section = t.entry(s.to_owned()).or_insert_with(|| toml::Value::Table(toml::Table::new()));
    if let Some(section) = section.as_table_mut() {
        match v {
            Some(v) => {
                section.insert(f.to_owned(), v);
            }
            None => {
                section.remove(f);
            }
        }
    }
}

/// Saved settings plus schema defaults and values known from the project
/// (`default_from = "project.title"`). Never invents anything else.
pub fn effective_settings(schema: &ConfigSchema, saved: &toml::Table, title: &str, version: &str) -> toml::Table {
    let mut out = saved.clone();
    for section in &schema.sections {
        for f in &section.fields {
            let key = format!("{}.{}", section.id, f.id);
            if get(&out, &key).is_some() {
                continue;
            }
            let value = match f.default_from.as_str() {
                "project.title" if !title.is_empty() => Some(toml::Value::String(title.to_owned())),
                "project.version" if !version.is_empty() => Some(toml::Value::String(version.to_owned())),
                _ => f.default.clone(),
            };
            if value.is_some() {
                set(&mut out, &key, value);
            }
        }
    }
    out
}

fn list_setting(t: &toml::Table, key: &str) -> Vec<String> {
    match get(t, key) {
        Some(toml::Value::Array(a)) => a.iter().filter_map(|v| v.as_str().map(String::from)).collect(),
        _ => Vec::new(),
    }
}

/// Where a Hook keeps per-user data (outside projects and its install folder).
pub fn user_dir(hook: &str) -> Option<PathBuf> {
    kit_dir().map(|d| d.join("hook-data").join(hook))
}

fn jobs_dir(hook: &str) -> Option<PathBuf> {
    kit_dir().map(|d| d.join("hook-jobs").join(hook))
}

// ---------------------------------------------------------------- records

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum JobStatus {
    Running,
    Waiting,
    Succeeded,
    Failed,
    Cancelled,
    /// Kit closed while it ran; uploads are never resumed automatically.
    Interrupted,
}

impl JobStatus {
    fn label(self) -> &'static str {
        match self {
            Self::Running => "Running",
            Self::Waiting => "Waiting for you",
            Self::Succeeded => "Done",
            Self::Failed => "Failed",
            Self::Cancelled => "Cancelled",
            Self::Interrupted => "Interrupted",
        }
    }
    fn api(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Waiting => "waiting",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::Cancelled | Self::Interrupted => "cancelled",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CheckRecord {
    pub id: String,
    pub section: String,
    pub label: String,
    pub status: CheckStatus,
    pub detail: String,
    pub fulfilment: Fulfilment,
    pub field: Option<String>,
    pub url: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct JobRecord {
    pub id: String,
    pub hook: String,
    pub stage: Stage,
    pub project: String,
    pub started_at: u64,
    pub finished_at: Option<u64>,
    pub status: JobStatus,
    pub message: String,
    #[serde(default)]
    pub details: String,
    #[serde(default)]
    pub platform_build: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub checks: Vec<CheckRecord>,
    #[serde(default)]
    pub artifacts: Vec<(String, PathBuf)>,
    #[serde(default)]
    pub builds: BTreeMap<String, PathBuf>,
    #[serde(default)]
    pub settings_hash: String,
    pub work_dir: PathBuf,
    #[serde(default)]
    pub need: Option<(Need, String, Option<String>)>,
}

fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn save_record(r: &JobRecord) {
    let Some(dir) = jobs_dir(&r.hook) else { return };
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join(format!("{}.json", r.id));
    let partial = dir.join(format!(".{}.json.partial", r.id));
    if let Ok(bytes) = serde_json::to_vec_pretty(r) {
        if std::fs::write(&partial, bytes).is_ok() {
            let _ = std::fs::rename(&partial, &path);
        }
    }
}

/// A Hook's job history, newest first. Records left "running" by a previous
/// Kit session are marked interrupted (their process is gone).
pub fn history(hook: &str, live: Option<&str>) -> Vec<JobRecord> {
    let Some(dir) = jobs_dir(hook) else { return Vec::new() };
    let Ok(entries) = std::fs::read_dir(&dir) else { return Vec::new() };
    let mut out: Vec<JobRecord> = entries
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .filter_map(|e| serde_json::from_slice::<JobRecord>(&std::fs::read(e.path()).ok()?).ok())
        .collect();
    for r in &mut out {
        if matches!(r.status, JobStatus::Running | JobStatus::Waiting) && live != Some(r.id.as_str()) {
            r.status = JobStatus::Interrupted;
            r.message = "Kit closed while this was running. Run it again; interrupted uploads don't resume.".into();
            r.finished_at.get_or_insert(r.started_at);
            save_record(r);
        }
    }
    out.sort_by(|a, b| b.started_at.cmp(&a.started_at));
    for old in out.iter().skip(HISTORY_KEEP) {
        let _ = std::fs::remove_file(dir.join(format!("{}.json", old.id)));
        let _ = std::fs::remove_dir_all(&old.work_dir);
    }
    out.truncate(HISTORY_KEEP);
    out
}

/// The latest successful package whose builds still exist, for these settings.
pub fn reusable_builds(history: &[JobRecord], settings_hash: &str) -> Option<BTreeMap<String, PathBuf>> {
    history
        .iter()
        .find(|r| r.stage == Stage::Package && r.status == JobStatus::Succeeded && r.settings_hash == settings_hash)
        .filter(|r| !r.builds.is_empty() && r.builds.values().all(|p| p.exists()))
        .map(|r| r.builds.clone())
}

pub fn settings_hash(settings: &toml::Table) -> String {
    let text = toml::to_string(settings).unwrap_or_default();
    kit_circuit::package::sha256_hex(text.as_bytes())[..16].to_owned()
}

// ---------------------------------------------------------------- jobs

/// What a background job reports to the UI.
pub enum JobMsg {
    Event(Event),
    Building(String),
    Done(Box<JobRecord>),
}

pub struct JobHandle {
    pub record: JobRecord,
    rx: Receiver<JobMsg>,
    cancel: Arc<AtomicBool>,
    pub progress: Option<(String, Option<f32>)>,
    pub log: Vec<String>,
    started: Instant,
}

impl JobHandle {
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
    }

    pub fn cancelling(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }

    /// Apply the job's messages. Returns the final record when it finished.
    pub fn poll(&mut self) -> Option<JobRecord> {
        let mut done = None;
        while let Ok(m) = self.rx.try_recv() {
            match m {
                JobMsg::Building(what) => self.progress = Some((what, None)),
                JobMsg::Event(e) => apply_event(&mut self.record, &mut self.progress, &mut self.log, e),
                JobMsg::Done(r) => done = Some(*r),
            }
        }
        if let Some(r) = &done {
            self.record = r.clone();
        }
        done
    }
}

fn apply_event(r: &mut JobRecord, progress: &mut Option<(String, Option<f32>)>, log: &mut Vec<String>, e: Event) {
    match e {
        Event::Progress { message, fraction } => *progress = Some((message, fraction)),
        Event::Log { line } => {
            log.push(line);
            if log.len() > LOG_KEEP {
                log.drain(..log.len() - LOG_KEEP);
            }
        }
        Event::Check { id, section, label, status, detail, fulfilment, field, url } => {
            r.checks.retain(|c| c.id != id);
            r.checks.push(CheckRecord { id, section, label, status, detail, fulfilment, field, url });
        }
        Event::Artifact { label, path } => r.artifacts.push((label, path)),
        Event::Need { need, message, url } => r.need = Some((need, message, url)),
        Event::Result { ok, message, details, platform_build, url } => {
            r.status = if ok { JobStatus::Succeeded } else { JobStatus::Failed };
            r.message = message;
            r.details = details;
            if platform_build.is_some() {
                r.platform_build = platform_build;
            }
            if url.is_some() {
                r.url = url;
            }
        }
    }
}

/// Everything a job needs, captured on the UI thread.
pub struct JobSpec {
    pub hook: &'static External,
    pub stage: Stage,
    pub project_root: PathBuf,
    pub title: String,
    pub version: String,
    pub settings: toml::Table,
    /// Platforms Kit should build first (empty for validate/sign-in/out).
    pub builds: Vec<String>,
    /// Builds from an earlier package to reuse instead of rebuilding.
    pub reuse: Option<BTreeMap<String, PathBuf>>,
    pub buildable: Vec<String>,
    pub bin_dir: PathBuf,
    pub authorized: bool,
    /// The developer's Kit sign-in, for mirroring status (never sent to the Hook).
    pub rex_token: Option<String>,
}

pub fn start(spec: JobSpec) -> Result<JobHandle> {
    let jobs = jobs_dir(&spec.hook.manifest.id).context("no Kit settings folder")?;
    // Unique even for jobs started in the same second (sortable by time).
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(0);
    let id = format!(
        "{}-{:09}-{}-{}-{}",
        unix_now(),
        nanos,
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed),
        spec.stage.as_str()
    );
    let work_dir = jobs.join(&id);
    std::fs::create_dir_all(&work_dir)?;
    let record = JobRecord {
        id,
        hook: spec.hook.manifest.id.clone(),
        stage: spec.stage,
        project: spec.title.clone(),
        started_at: unix_now(),
        finished_at: None,
        status: JobStatus::Running,
        message: String::new(),
        details: String::new(),
        platform_build: None,
        url: None,
        checks: Vec::new(),
        artifacts: Vec::new(),
        builds: BTreeMap::new(),
        settings_hash: settings_hash(&spec.settings),
        work_dir,
        need: None,
    };
    save_record(&record);
    let (tx, rx) = channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let (thread_record, thread_cancel) = (record.clone(), cancel.clone());
    std::thread::Builder::new().name(format!("kit-hook-{}", record.hook)).spawn(move || {
        let r = run_job(spec, thread_record, &tx, &thread_cancel);
        save_record(&r);
        let _ = tx.send(JobMsg::Done(Box::new(r)));
    })?;
    Ok(JobHandle { record, rx, cancel, progress: None, log: Vec::new(), started: Instant::now() })
}

enum Mirror {
    Update(kit_circuit::registry::JobUpdate),
    Log(String),
}

/// Mirror status and redacted logs to the Circuit API on its own thread;
/// failures never affect the job. A remote cancel request sets `cancel`.
fn mirror(spec: &JobSpec, cancel: Arc<AtomicBool>) -> Option<Sender<Mirror>> {
    let token = spec.rex_token.clone()?;
    let (tx, rx) = channel::<Mirror>();
    let (hook, project, stage) = (spec.hook.manifest.id.clone(), spec.title.clone(), spec.stage.as_str());
    std::thread::Builder::new()
        .name("kit-hook-mirror".into())
        .spawn(move || {
            let client = kit_circuit::registry::Client::new(kit_circuit::registry::api_base(), Some(token));
            let job = match client.create_job(&hook, &project, stage) {
                Ok(j) => j,
                Err(e) => {
                    log::debug!("hook job mirror unavailable: {e}");
                    return;
                }
            };
            let mut lines = Vec::new();
            let mut pending: Option<kit_circuit::registry::JobUpdate> = None;
            let mut last = Instant::now() - Duration::from_secs(10);
            loop {
                let msg = rx.recv_timeout(Duration::from_millis(500));
                let closed = matches!(msg, Err(std::sync::mpsc::RecvTimeoutError::Disconnected));
                match msg {
                    Ok(Mirror::Update(u)) => pending = Some(u),
                    Ok(Mirror::Log(l)) => lines.push(l),
                    Err(_) => {}
                }
                if closed || last.elapsed() >= Duration::from_secs(2) {
                    if !lines.is_empty() {
                        for chunk in std::mem::take(&mut lines).chunks(200) {
                            let _ = client.append_job_logs(&job.id, chunk);
                        }
                    }
                    let update = pending.take().unwrap_or_default();
                    if let Ok(remote) = client.update_job(&job.id, &update) {
                        if remote.cancel_requested {
                            cancel.store(true, Ordering::SeqCst);
                        }
                    }
                    last = Instant::now();
                }
                if closed {
                    break;
                }
            }
        })
        .ok()?;
    Some(tx)
}

fn run_job(spec: JobSpec, mut record: JobRecord, tx: &Sender<JobMsg>, cancel: &Arc<AtomicBool>) -> JobRecord {
    let mirror = mirror(&spec, cancel.clone());
    let secrets: Vec<String> = spec.rex_token.iter().cloned().collect();
    let say = |e: Event, record: &mut JobRecord, mirror: &Option<Sender<Mirror>>| {
        if let Some(m) = mirror {
            match &e {
                Event::Log { line } => {
                    let _ = m.send(Mirror::Log(line.clone()));
                }
                Event::Progress { message, fraction } => {
                    let _ = m.send(Mirror::Update(kit_circuit::registry::JobUpdate {
                        message: Some(message.clone()),
                        fraction: *fraction,
                        ..Default::default()
                    }));
                }
                _ => {}
            }
        }
        let mut progress = None;
        let mut log = Vec::new();
        apply_event(record, &mut progress, &mut log, e.clone());
        let _ = tx.send(JobMsg::Event(e));
    };
    let finish = |mut record: JobRecord, status: JobStatus, message: String, mirror: Option<Sender<Mirror>>| {
        if record.status == JobStatus::Running || status != JobStatus::Succeeded {
            record.status = status;
        }
        if record.message.is_empty() || status != JobStatus::Succeeded {
            record.message = message;
        }
        if record.need.is_some() && record.status == JobStatus::Running {
            record.status = JobStatus::Waiting;
        }
        record.finished_at = Some(unix_now());
        if let Some(m) = mirror {
            let _ = m.send(Mirror::Update(kit_circuit::registry::JobUpdate {
                status: Some(record.status.api().into()),
                message: Some(record.message.clone()),
                platform_build: record.platform_build.clone(),
                ..Default::default()
            }));
        }
        record
    };

    // 1. Kit builds the platforms the Hook packages, from a project snapshot.
    let mut builds = BTreeMap::new();
    if let Some(reuse) = spec.reuse.clone().filter(|_| !spec.builds.is_empty()) {
        say(Event::log("Reusing the builds from your last package (same settings)."), &mut record, &mirror);
        builds = reuse;
    } else {
        for platform_id in &spec.builds {
            if cancel.load(Ordering::SeqCst) {
                return finish(record, JobStatus::Cancelled, "Cancelled.".into(), mirror);
            }
            let Some(platform) = crate::export::platform(platform_id) else { continue };
            let what = format!("Building your game for {}…", platform.name);
            let _ = tx.send(JobMsg::Building(what.clone()));
            say(Event::progress(what, None), &mut record, &mirror);
            let dest = record.work_dir.join("builds").join(platform_id);
            let job = crate::export::ExportJob {
                platform,
                availability: crate::export::availability_for(&platform, &spec.bin_dir, None),
                bin_dir: spec.bin_dir.clone(),
                root: spec.project_root.clone(),
                title: spec.title.clone(),
                dest,
                protection: crate::export::Protection::Standard,
                key_file: None,
            };
            match job.run() {
                Ok(path) => {
                    builds.insert(platform_id.clone(), path);
                }
                Err(e) => {
                    record.details = format!("{e:#}");
                    return finish(record, JobStatus::Failed, format!("Kit couldn't build {}.", platform.name), mirror);
                }
            }
        }
    }
    record.builds = builds.clone();

    // 2. Run the Hook stage.
    let out = record.work_dir.join("out");
    let _ = std::fs::create_dir_all(&out);
    let request = Request {
        protocol: protocol::PROTOCOL,
        project: spec.project_root.clone(),
        title: spec.title.clone(),
        version: spec.version.clone(),
        kit_version: env!("CARGO_PKG_VERSION").to_owned(),
        build_id: kit::BUILD_ID.to_owned(),
        kit_dir: spec.bin_dir.clone(),
        settings: match serde_json::to_value(&spec.settings) {
            Ok(serde_json::Value::Object(m)) => m,
            _ => Default::default(),
        },
        builds,
        buildable: spec.buildable.clone(),
        work_dir: record.work_dir.clone(),
        out,
        user_dir: user_dir(&spec.hook.manifest.id).unwrap_or_default(),
        authorized: spec.authorized && spec.stage == Stage::Upload,
    };
    let _ = std::fs::create_dir_all(&request.user_dir);
    let request_path = record.work_dir.join("request.json");
    if let Err(e) = serde_json::to_vec_pretty(&request).map_err(anyhow::Error::from).and_then(|b| Ok(std::fs::write(&request_path, b)?)) {
        record.details = format!("{e:#}");
        return finish(record, JobStatus::Failed, "Couldn't prepare the Hook's request.".into(), mirror);
    }
    let mut child = match spawn_stage(spec.hook, spec.stage, &request_path, &record.work_dir) {
        Ok(c) => c,
        Err(e) => {
            record.details = format!("{e:#}");
            return finish(record, JobStatus::Failed, "The Hook couldn't start.".into(), mirror);
        }
    };
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let stdin: Arc<Mutex<Option<ChildStdin>>> = Arc::new(Mutex::new(child.stdin.take()));
    let child = Arc::new(Mutex::new(child));

    // Cancellation: close stdin (the Hook stops its tools), then kill.
    let watcher = {
        let (cancel, stdin, child) = (cancel.clone(), stdin.clone(), child.clone());
        std::thread::spawn(move || {
            let mut asked: Option<Instant> = None;
            loop {
                std::thread::sleep(Duration::from_millis(100));
                if child.lock().map(|mut c| c.try_wait().ok().flatten().is_some()).unwrap_or(true) {
                    return;
                }
                if cancel.load(Ordering::SeqCst) {
                    match asked {
                        None => {
                            stdin.lock().ok().map(|mut s| s.take());
                            asked = Some(Instant::now());
                        }
                        Some(t) if t.elapsed() > CANCEL_GRACE => {
                            if let Ok(mut c) = child.lock() {
                                kill_tree(&mut c);
                            }
                            return;
                        }
                        _ => {}
                    }
                }
            }
        })
    };
    let (line_tx, line_rx) = channel::<(bool, String)>();
    if let Some(err) = stderr {
        let line_tx = line_tx.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(err).lines().map_while(Result::ok) {
                let _ = line_tx.send((false, line));
            }
        });
    }
    if let Some(out) = stdout {
        std::thread::spawn(move || {
            for line in BufReader::new(out).lines().map_while(Result::ok) {
                let _ = line_tx.send((true, line));
            }
        });
    } else {
        drop(line_tx);
    }
    let mut log_file = std::fs::File::create(record.work_dir.join("log.txt")).ok();
    let secret_refs: Vec<&str> = secrets.iter().map(String::as_str).collect();
    for (is_stdout, line) in line_rx {
        let event = if is_stdout { Event::parse(&line) } else { Event::log(line) };
        let event = match event {
            Event::Log { line } => Event::Log { line: protocol::redact(&line, &secret_refs) },
            other => other,
        };
        if let (Some(f), Event::Log { line }) = (log_file.as_mut(), &event) {
            let _ = writeln!(f, "{line}");
        }
        say(event, &mut record, &mirror);
    }
    let status = child.lock().ok().and_then(|mut c| c.wait().ok());
    let _ = watcher.join();
    if cancel.load(Ordering::SeqCst) {
        return finish(record, JobStatus::Cancelled, "Cancelled.".into(), mirror);
    }
    match status {
        _ if record.status == JobStatus::Failed => {
            let msg = record.message.clone();
            finish(record, JobStatus::Failed, msg, mirror)
        }
        _ if record.status == JobStatus::Succeeded => {
            let msg = record.message.clone();
            finish(record, JobStatus::Succeeded, msg, mirror)
        }
        Some(s) if s.success() => {
            let msg = if record.need.is_some() { "Waiting for you." } else { "Done." };
            finish(record, JobStatus::Succeeded, msg.into(), mirror)
        }
        other => {
            let why = other.map(|s| s.to_string()).unwrap_or_else(|| "it couldn't be waited on".into());
            finish(record, JobStatus::Failed, format!("The Hook stopped unexpectedly ({why})."), mirror)
        }
    }
}

/// Stop a Hook and everything it started (its own tools, e.g. SteamCMD), so
/// nothing keeps running or uploading after a cancel.
fn kill_tree(child: &mut Child) {
    #[cfg(unix)]
    {
        // The Hook leads its own process group (see `spawn_stage`).
        let pgid = child.id() as libc::pid_t;
        unsafe {
            libc::kill(-pgid, libc::SIGKILL);
        }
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

/// Spawn `<program> <stage> --request <file>` safely: no shell, a regular file
/// inside the Hook folder, run in the job's own folder with stdin kept open,
/// leading its own process group so a cancel can stop all of it.
fn spawn_stage(hook: &External, stage: Stage, request: &Path, work_dir: &Path) -> Result<Child> {
    let meta = std::fs::symlink_metadata(&hook.dir).context("reading the Hook folder")?;
    ensure!(meta.is_dir() && !meta.file_type().is_symlink(), "the Hook folder is not trusted");
    let program = hook.dir.join(&hook.command);
    let meta = std::fs::symlink_metadata(&program).with_context(|| format!("{} is missing", program.display()))?;
    ensure!(meta.is_file() && !meta.file_type().is_symlink(), "the Hook's exporter is not a regular file");
    let mut command = Command::new(&program);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    command
        .arg(stage.as_str())
        .arg("--request")
        .arg(request)
        .current_dir(work_dir)
        .env_remove("KIT_REX_TOKEN")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("starting {}", program.display()))
}

// ---------------------------------------------------------------- UI

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
enum Tab {
    #[default]
    Settings,
    Readiness,
    History,
}

/// Per-Hook panel state in the Export wizard.
#[derive(Default)]
pub struct HookPanel {
    hook: Option<String>,
    project: Option<PathBuf>,
    schema: Option<ConfigSchema>,
    saved: toml::Table,
    settings: toml::Table,
    dirty_since: Option<Instant>,
    tab: Tab,
    job: Option<JobHandle>,
    history: Vec<JobRecord>,
    authorize: bool,
    show_log: bool,
    error: Option<String>,
    focus: Option<String>,
}

impl HookPanel {
    fn load(&mut self, ed: &Editor, external: &External) {
        let Some(project) = ed.project.as_ref() else { return };
        let root = project.root().to_path_buf();
        if self.hook.as_deref() == Some(external.manifest.id.as_str()) && self.project.as_ref() == Some(&root) {
            return;
        }
        self.flush();
        self.hook = Some(external.manifest.id.clone());
        self.project = Some(root.clone());
        self.schema = load_schema(external);
        self.saved = load_settings(&root, &external.manifest.id);
        self.settings = match &self.schema {
            Some(s) => effective_settings(s, &self.saved, &project.config.project.title, &project_version(ed)),
            None => self.saved.clone(),
        };
        self.history = history(&external.manifest.id, self.job.as_ref().map(|j| j.record.id.as_str()));
        self.error = None;
    }

    /// Write pending settings (also called when the panel changes Hook).
    pub fn flush(&mut self) {
        if self.dirty_since.take().is_none() {
            return;
        }
        if let (Some(root), Some(hook)) = (&self.project, &self.hook) {
            match save_settings(root, hook, &self.settings) {
                Ok(()) => self.saved = self.settings.clone(),
                Err(e) => self.error = Some(format!("Couldn't save the {hook} settings: {e:#}")),
            }
        }
    }
}

fn project_version(ed: &Editor) -> String {
    ed.project
        .as_ref()
        .and_then(|p| std::fs::read_to_string(p.root().join(kit::resource::PROJECT_FILE)).ok())
        .and_then(|t| t.parse::<toml::Table>().ok())
        .and_then(|t| t.get("project")?.get("version")?.as_str().map(String::from))
        .unwrap_or_default()
}

/// Wrapped text indented under a row (long text never widens the dialog).
fn note(ui: &mut egui::Ui, indent: f32, text: impl Into<egui::WidgetText>) {
    ui.horizontal_top(|ui| {
        ui.add_space(indent);
        ui.vertical(|ui| {
            ui.set_max_width(ui.available_width());
            ui.add(egui::Label::new(text).wrap());
        });
    });
}

fn status_color(s: CheckStatus) -> Color32 {
    match s {
        CheckStatus::Ready => AXIS_Y(),
        CheckStatus::NeedsAttention => WARN(),
        CheckStatus::Missing => ERROR(),
        CheckStatus::RequiresPlatform => ACCENT(),
        CheckStatus::NotApplicable => MUTED(),
    }
}

fn pill(ui: &mut egui::Ui, text: &str, color: Color32) {
    Frame::new()
        .fill(color.gamma_multiply(0.14))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(6, 1))
        .show(ui, |ui| {
            ui.label(RichText::new(text).size(10.5).color(color));
        });
}

/// One settings field. Returns true when it changed.
fn field_ui(ui: &mut egui::Ui, key: &str, f: &Field, settings: &mut toml::Table, focused: bool) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        let label_text = if f.required { format!("{} *", f.label) } else { f.label.clone() };
        let label = RichText::new(label_text).size(12.0).color(if focused { ACCENT() } else { LABEL() });
        ui.add_sized([150.0, 20.0], egui::Label::new(label).truncate());
        // Leave room for the ↗ link button (and its spacing) on every row.
        let width = (ui.available_width() - 44.0).max(80.0);
        match f.kind {
            FieldType::Text | FieldType::Path => {
                let mut text = get(settings, key).and_then(|v| v.as_str()).unwrap_or_default().to_owned();
                let r = ui.add(egui::TextEdit::singleline(&mut text).hint_text(&f.placeholder).desired_width(width));
                if r.changed() {
                    set(settings, key, (!text.is_empty()).then(|| toml::Value::String(text)));
                    changed = true;
                }
            }
            FieldType::Multiline | FieldType::List => {
                let list = f.kind == FieldType::List;
                let mut text = if list {
                    list_setting(settings, key).join("\n")
                } else {
                    get(settings, key).and_then(|v| v.as_str()).unwrap_or_default().to_owned()
                };
                let r = ui.add(
                    egui::TextEdit::multiline(&mut text).hint_text(&f.placeholder).desired_rows(2).desired_width(width),
                );
                if r.changed() {
                    let value = if list {
                        let items: Vec<toml::Value> = text
                            .lines()
                            .map(str::trim)
                            .filter(|l| !l.is_empty())
                            .map(|l| toml::Value::String(l.to_owned()))
                            .collect();
                        (!items.is_empty()).then_some(toml::Value::Array(items))
                    } else {
                        (!text.is_empty()).then(|| toml::Value::String(text))
                    };
                    set(settings, key, value);
                    changed = true;
                }
            }
            FieldType::Number => {
                let mut n = get(settings, key)
                    .and_then(|v| v.as_float().or_else(|| v.as_integer().map(|i| i as f64)))
                    .unwrap_or(f.min.unwrap_or(0.0));
                let mut drag = egui::DragValue::new(&mut n);
                if let (Some(lo), Some(hi)) = (f.min, f.max) {
                    drag = drag.range(lo..=hi);
                }
                if ui.add(drag).changed() {
                    set(settings, key, Some(toml::Value::Float(n)));
                    changed = true;
                }
            }
            FieldType::Bool => {
                let mut b = get(settings, key).and_then(|v| v.as_bool()).unwrap_or(false);
                if ui.checkbox(&mut b, "").changed() {
                    set(settings, key, Some(toml::Value::Boolean(b)));
                    changed = true;
                }
            }
            FieldType::Choice => {
                let current = get(settings, key).and_then(|v| v.as_str()).unwrap_or_default().to_owned();
                let shown = f.options.iter().find(|o| o.value == current).map_or("—", |o| o.label.as_str());
                egui::ComboBox::from_id_salt(("hook_choice", key)).selected_text(shown).width(width).show_ui(ui, |ui| {
                    for o in &f.options {
                        if ui.selectable_label(o.value == current, &o.label).clicked() {
                            set(settings, key, Some(toml::Value::String(o.value.clone())));
                            changed = true;
                        }
                    }
                });
            }
            FieldType::MultiChoice => {
                let mut chosen = list_setting(settings, key);
                ui.vertical(|ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.set_max_width(width);
                        for o in &f.options {
                            let mut on = chosen.contains(&o.value);
                            if ui.checkbox(&mut on, RichText::new(&o.label).size(11.5)).changed() {
                                chosen.retain(|v| v != &o.value);
                                if on {
                                    chosen.push(o.value.clone());
                                }
                                changed = true;
                            }
                        }
                    });
                });
                if changed {
                    let items: Vec<toml::Value> = chosen.into_iter().map(toml::Value::String).collect();
                    set(settings, key, (!items.is_empty()).then_some(toml::Value::Array(items)));
                }
            }
        }
        if !f.url.is_empty() && ui.small_button("↗").on_hover_text(&f.url).clicked() {
            crate::export::open_url(&f.url);
        }
    });
    if !f.help.is_empty() || f.fulfilment == Some(Fulfilment::Manual) {
        let mut text = f.help.clone();
        if f.fulfilment == Some(Fulfilment::Manual) {
            if !text.is_empty() {
                text.push(' ');
            }
            text.push_str("Completed on the platform's site; Kit only checks it.");
        }
        note(ui, 154.0, RichText::new(text).size(10.5).color(MUTED()));
    }
    changed
}

/// The Hook panel inside Export, for a staged Hook. Returns nothing; all
/// actions start background jobs.
pub fn panel(ui: &mut egui::Ui, ed: &mut Editor, st: &mut HookPanel, platform: &Platform, external: &'static External) {
    ui.set_max_width(ui.available_width());
    st.load(ed, external);
    // Background job progress.
    if let Some(job) = st.job.as_mut() {
        ui.ctx().request_repaint_after(Duration::from_millis(100));
        if let Some(done) = job.poll() {
            st.job = None;
            if done.stage == Stage::Validate {
                st.tab = Tab::Readiness;
            }
            let live = None;
            st.history = history(&external.manifest.id, live);
            if done.status == JobStatus::Succeeded && done.stage == Stage::Upload {
                ed.notify(done.message.clone());
            }
        }
    }
    if st.dirty_since.is_some_and(|t| t.elapsed() > Duration::from_millis(600)) {
        st.flush();
    }
    let site = external.manifest.name.clone();
    let m = &external.manifest;
    ui.label(
        RichText::new(format!("{} Hook {} · managed by the Hook Manager", m.name, m.version)).size(11.5).color(MUTED()),
    );
    if let Some(e) = &st.error {
        ui.label(RichText::new(e).size(11.5).color(ERROR()));
    }
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.selectable_value(&mut st.tab, Tab::Settings, "Settings");
        let latest_checks = st.history.iter().find(|r| r.stage == Stage::Validate).map(|r| r.checks.len()).unwrap_or(0);
        ui.selectable_value(&mut st.tab, Tab::Readiness, format!("Readiness ({latest_checks})"));
        ui.selectable_value(&mut st.tab, Tab::History, "History");
    });
    ui.separator();
    egui::ScrollArea::vertical().id_salt(("hook_panel", platform.id)).auto_shrink([false, true]).max_height(320.0).show(ui, |ui| match st.tab {
        Tab::Settings => settings_tab(ui, st),
        Tab::Readiness => readiness_tab(ui, st, &site),
        Tab::History => history_tab(ui, st),
    });
    ui.separator();
    actions(ui, ed, st, external);
}

fn settings_tab(ui: &mut egui::Ui, st: &mut HookPanel) {
    let Some(schema) = st.schema.clone() else {
        ui.label(RichText::new("This Hook has no settings.").color(MUTED()));
        return;
    };
    let problems = schema::validate(&schema, &st.settings);
    for section in &schema.sections {
        egui::CollapsingHeader::new(RichText::new(&section.title).strong().color(TEXT_STRONG()))
            .id_salt(("hook_section", &section.id))
            .default_open(section.id == schema.sections[0].id || st.focus.as_deref().is_some_and(|f| f.starts_with(&section.id)))
            .show(ui, |ui| {
                if !section.description.is_empty() {
                    note(ui, 0.0, RichText::new(&section.description).size(11.0).color(MUTED()));
                }
                for f in &section.fields {
                    if !f.visible_if.is_empty() && get(&st.settings, &f.visible_if).and_then(|v| v.as_bool()) != Some(true) {
                        continue;
                    }
                    let key = format!("{}.{}", section.id, f.id);
                    let focused = st.focus.as_deref() == Some(key.as_str());
                    if field_ui(ui, &key, f, &mut st.settings, focused) {
                        st.dirty_since = Some(Instant::now());
                    }
                    for p in problems.iter().filter(|p| p.key == key) {
                        note(ui, 154.0, RichText::new(&p.message).size(10.5).color(status_color(p.status)));
                    }
                }
            });
    }
}

fn readiness_tab(ui: &mut egui::Ui, st: &mut HookPanel, site: &str) {
    let Some(last) = st.history.iter().find(|r| r.stage == Stage::Validate && !r.checks.is_empty()).cloned() else {
        ui.label(RichText::new("Run Check readiness to see what's ready and what's missing.").color(MUTED()));
        return;
    };
    let ready = last.checks.iter().filter(|c| c.status == CheckStatus::Ready).count();
    ui.label(RichText::new(format!("{ready} of {} ready", last.checks.len())).size(11.5).color(LABEL()));
    let mut sections: Vec<&str> = Vec::new();
    for c in &last.checks {
        if !sections.contains(&c.section.as_str()) {
            sections.push(&c.section);
        }
    }
    for section in sections {
        crate::widgets::section_label(ui, &section.to_uppercase());
        for c in last.checks.iter().filter(|c| c.section == section) {
            ui.horizontal(|ui| {
                pill(ui, &c.status.label(site), status_color(c.status));
                // Keep room for the Fix / Open buttons; the label truncates.
                let reserve = if c.field.is_some() { 48.0 } else { 0.0 } + if c.url.is_some() { 80.0 } else { 0.0 };
                ui.scope(|ui| {
                    ui.set_max_width((ui.available_width() - reserve).max(40.0));
                    ui.add(egui::Label::new(RichText::new(&c.label).size(12.0).color(TEXT())).truncate());
                });
                if let Some(field) = &c.field {
                    if ui.small_button("Fix").clicked() {
                        st.focus = Some(field.clone());
                        st.tab = Tab::Settings;
                    }
                }
                if let Some(url) = &c.url {
                    if ui.small_button("Open ↗").on_hover_text(url).clicked() {
                        crate::export::open_url(url);
                    }
                }
            });
            if !c.detail.is_empty() {
                note(ui, 12.0, RichText::new(&c.detail).size(10.5).color(MUTED()));
            }
        }
    }
}

fn history_tab(ui: &mut egui::Ui, st: &HookPanel) {
    if st.history.is_empty() {
        ui.label(RichText::new("No jobs yet.").color(MUTED()));
        return;
    }
    for r in &st.history {
        ui.horizontal(|ui| {
            let color = match r.status {
                JobStatus::Succeeded => AXIS_Y(),
                JobStatus::Failed | JobStatus::Interrupted => ERROR(),
                JobStatus::Waiting => WARN(),
                _ => MUTED(),
            };
            pill(ui, r.status.label(), color);
            ui.label(RichText::new(stage_label(r.stage)).size(12.0).color(TEXT()));
            if let Some(b) = &r.platform_build {
                ui.label(RichText::new(format!("Build {b}")).size(11.0).monospace().color(LABEL()));
            }
            ui.add(egui::Label::new(RichText::new(&r.message).size(11.0).color(MUTED())).truncate())
                .on_hover_text(&r.message);
        });
    }
}

fn stage_label(s: Stage) -> &'static str {
    match s {
        Stage::Validate => "Check readiness",
        Stage::Package => "Build & package",
        Stage::Preview => "Preview",
        Stage::Upload => "Upload",
        Stage::SignIn => "Sign in",
        Stage::SignOut => "Sign out",
    }
}

fn start_stage(ed: &mut Editor, st: &mut HookPanel, external: &'static External, stage: Stage) {
    st.flush();
    if ed.project.is_none() {
        return;
    }
    // Builds snapshot the saved project, so save the open scene first.
    if ed.scene_dirty() {
        if let Err(e) = ed.save_scene() {
            st.error = Some(format!("Save the scene first: {e:#}"));
            return;
        }
    }
    let version = project_version(ed);
    let Some(project) = ed.project.as_ref() else { return };
    let bin_dir = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf)).unwrap_or_default();
    let buildable: Vec<String> = ["windows", "linux", "mac"]
        .into_iter()
        .filter(|id| {
            crate::export::platform(id)
                .is_some_and(|p| crate::export::availability_for(&p, &bin_dir, None).can_export())
        })
        .map(String::from)
        .collect();
    let wanted = if external.builds_setting.is_empty() {
        external.builds.clone()
    } else {
        list_setting(&st.settings, &external.builds_setting)
    };
    let builds: Vec<String> = if matches!(stage, Stage::Package | Stage::Preview | Stage::Upload) {
        wanted.into_iter().filter(|b| external.builds.contains(b) && buildable.contains(b)).collect()
    } else {
        Vec::new()
    };
    let reuse = matches!(stage, Stage::Preview | Stage::Upload)
        .then(|| reusable_builds(&st.history, &settings_hash(&st.settings)))
        .flatten();
    let spec = JobSpec {
        hook: external,
        stage,
        project_root: project.root().to_path_buf(),
        title: project.config.project.title.clone(),
        version,
        settings: st.settings.clone(),
        builds,
        reuse,
        buildable,
        bin_dir,
        authorized: stage == Stage::Upload && st.authorize,
        rex_token: crate::export::config_dir().and_then(|d| kit_rex::TokenStore::new(d.join("rex_token")).load()),
    };
    match start(spec) {
        Ok(job) => {
            st.job = Some(job);
            st.error = None;
            if stage == Stage::Upload {
                st.authorize = false;
            }
        }
        Err(e) => st.error = Some(format!("Couldn't start: {e:#}")),
    }
}

fn actions(ui: &mut egui::Ui, ed: &mut Editor, st: &mut HookPanel, external: &'static External) {
    let busy = st.job.is_some();
    // Progress of the running job.
    if let Some(job) = &st.job {
        ui.horizontal(|ui| {
            ui.spinner();
            let text = job.progress.as_ref().map_or_else(|| format!("{}…", stage_label(job.record.stage)), |p| p.0.clone());
            ui.label(RichText::new(format!("{}s", job.started.elapsed().as_secs())).size(10.5).color(MUTED()));
            ui.add(egui::Label::new(RichText::new(text).size(12.0).color(LABEL())).truncate());
        });
        if let Some(f) = job.progress.as_ref().and_then(|p| p.1) {
            ui.add(egui::ProgressBar::new(f.clamp(0.0, 1.0)).desired_height(6.0));
        }
        ui.horizontal(|ui| {
            let label = if job.cancelling() { "Cancelling…" } else { "Cancel" };
            if ui.add_enabled(!job.cancelling(), egui::Button::new(label)).clicked() {
                job.cancel();
            }
            ui.toggle_value(&mut st.show_log, "Details");
        });
        if st.show_log {
            log_view(ui, &job.log);
        }
        return;
    }
    // Result of the latest job.
    if let Some(last) = st.history.first().cloned() {
        result_view(ui, st, &last);
    }
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        if ui.add_enabled(!busy, egui::Button::new("Check readiness")).clicked() {
            start_stage(ed, st, external, Stage::Validate);
        }
        if ui.add_enabled(!busy, egui::Button::new("Build & package")).clicked() {
            start_stage(ed, st, external, Stage::Package);
        }
        if ui.add_enabled(!busy, egui::Button::new("Preview")).on_hover_text("Run the platform's dry run; nothing is uploaded").clicked() {
            start_stage(ed, st, external, Stage::Preview);
        }
        let caps = &external.manifest.capabilities.authentication;
        if caps.publishing {
            if ui.add_enabled(!busy, egui::Button::new("Sign in…")).on_hover_text("Signs in with the platform's own tool; Kit never sees your password").clicked() {
                start_stage(ed, st, external, Stage::SignIn);
            }
            if ui.add_enabled(!busy, egui::Button::new("Sign out")).clicked() {
                start_stage(ed, st, external, Stage::SignOut);
            }
        }
    });
    ui.add_space(4.0);
    Frame::new()
        .stroke(Stroke::new(1.0, CARD_BORDER()))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.checkbox(
                &mut st.authorize,
                RichText::new(format!(
                    "I authorize uploading this build of “{}” to {}.",
                    ed.project.as_ref().map(|p| p.config.project.title.as_str()).unwrap_or(""),
                    external.manifest.name
                ))
                .size(11.5),
            );
            ui.label(
                RichText::new("Uploads never publish or change a live branch unless your settings say so; release happens on the platform's site.")
                    .size(10.5)
                    .color(MUTED()),
            );
            let upload = ui.add_enabled(!busy && st.authorize, egui::Button::new(format!("Upload to {}", external.manifest.name)));
            if upload.clicked() {
                start_stage(ed, st, external, Stage::Upload);
            }
        });
}

fn log_view(ui: &mut egui::Ui, log: &[String]) {
    egui::ScrollArea::vertical().id_salt("hook_log").max_height(140.0).stick_to_bottom(true).show(ui, |ui| {
        for line in log {
            ui.add(egui::Label::new(RichText::new(line).size(10.5).monospace().color(LABEL())).wrap());
        }
    });
}

fn result_view(ui: &mut egui::Ui, st: &mut HookPanel, r: &JobRecord) {
    let (icon, color) = match r.status {
        JobStatus::Succeeded => ("✔", AXIS_Y()),
        JobStatus::Waiting => ("⏸", WARN()),
        JobStatus::Cancelled => ("■", MUTED()),
        _ => ("✖", ERROR()),
    };
    Frame::new()
        .fill(color.gamma_multiply(0.10))
        .stroke(Stroke::new(1.0, color.gamma_multiply(0.6)))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(format!("{icon} {}: {}", stage_label(r.stage), r.message)).size(12.0).color(TEXT_STRONG()));
            if let Some((_, message, url)) = &r.need {
                ui.label(RichText::new(message).size(11.5).color(WARN()));
                if let Some(url) = url {
                    if ui.small_button("Open ↗").clicked() {
                        crate::export::open_url(url);
                    }
                }
            }
            if let Some(b) = &r.platform_build {
                ui.label(RichText::new(format!("Platform build ID: {b}")).size(11.5).monospace().color(LABEL()));
            }
            ui.horizontal(|ui| {
                if let Some(url) = &r.url {
                    if ui.small_button("Open on the platform ↗").clicked() {
                        crate::export::open_url(url);
                    }
                }
                let out = r.work_dir.join("out");
                if out.is_dir() && ui.small_button("📂 Output").clicked() {
                    crate::export::reveal(&out);
                }
                if !r.details.is_empty() {
                    ui.toggle_value(&mut st.show_log, "Technical details");
                }
            });
            if st.show_log && !r.details.is_empty() {
                ui.label(RichText::new(&r.details).size(10.5).monospace().color(LABEL()));
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn schema() -> ConfigSchema {
        ConfigSchema::parse(
            r#"
[[section]]
id = "application"
title = "Application"
[[section.field]]
id = "name"
label = "Name"
default_from = "project.title"
[[section.field]]
id = "version"
label = "Version"
default_from = "project.version"
[[section.field]]
id = "app_id"
label = "App ID"
[[section]]
id = "platforms"
title = "Platforms"
[[section.field]]
id = "targets"
label = "Targets"
type = "multi-choice"
default = ["windows", "linux"]
options = [{ value = "windows", label = "Windows" }, { value = "linux", label = "Linux" }]
"#,
        )
        .unwrap()
    }

    #[test]
    fn settings_are_saved_per_hook_without_touching_others() {
        let dir = tempfile::tempdir().unwrap();
        let mut steam = toml::Table::new();
        set(&mut steam, "application.app_id", Some(toml::Value::String("480".into())));
        save_settings(dir.path(), "steam", &steam).unwrap();
        let mut itch = toml::Table::new();
        set(&mut itch, "project.page", Some(toml::Value::String("kit/game".into())));
        save_settings(dir.path(), "itch", &itch).unwrap();
        assert_eq!(load_settings(dir.path(), "steam"), steam);
        assert_eq!(load_settings(dir.path(), "itch"), itch);
        assert!(load_settings(dir.path(), "missing").is_empty());
        assert!(!dir.path().join("hooks.settings.toml.partial").exists());
    }

    #[test]
    fn defaults_come_from_the_schema_and_project_only() {
        let e = effective_settings(&schema(), &toml::Table::new(), "Driftstone", "");
        assert_eq!(get(&e, "application.name").and_then(|v| v.as_str()), Some("Driftstone"));
        assert!(get(&e, "application.version").is_none(), "no version is invented");
        assert!(get(&e, "application.app_id").is_none());
        assert_eq!(list_setting(&e, "platforms.targets"), ["windows", "linux"]);
        let mut saved = toml::Table::new();
        set(&mut saved, "application.name", Some(toml::Value::String("Custom".into())));
        let e = effective_settings(&schema(), &saved, "Driftstone", "1.0");
        assert_eq!(get(&e, "application.name").and_then(|v| v.as_str()), Some("Custom"));
        assert_eq!(get(&e, "application.version").and_then(|v| v.as_str()), Some("1.0"));
    }

    #[test]
    fn package_builds_are_reused_only_for_the_same_settings() {
        let dir = tempfile::tempdir().unwrap();
        let build = dir.path().join("linux");
        std::fs::create_dir_all(&build).unwrap();
        let record = |stage, status, hash: &str| JobRecord {
            id: "1".into(),
            hook: "steam".into(),
            stage,
            project: "P".into(),
            started_at: 1,
            finished_at: Some(2),
            status,
            message: String::new(),
            details: String::new(),
            platform_build: None,
            url: None,
            checks: vec![],
            artifacts: vec![],
            builds: BTreeMap::from([("linux".to_owned(), build.clone())]),
            settings_hash: hash.into(),
            work_dir: dir.path().into(),
            need: None,
        };
        let h = vec![record(Stage::Package, JobStatus::Succeeded, "abc")];
        assert!(reusable_builds(&h, "abc").is_some());
        assert!(reusable_builds(&h, "other").is_none());
        assert!(reusable_builds(&[record(Stage::Package, JobStatus::Failed, "abc")], "abc").is_none());
        std::fs::remove_dir_all(&build).unwrap();
        assert!(reusable_builds(&h, "abc").is_none(), "deleted builds aren't reused");
    }

    #[cfg(unix)]
    fn fake_hook(dir: &Path, script: &str) -> &'static External {
        use std::os::unix::fs::PermissionsExt;
        std::fs::create_dir_all(dir).unwrap();
        let program = dir.join("hook.sh");
        std::fs::write(&program, script).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let manifest = kit_hook_sdk::HookManifest { id: "fake".into(), name: "Fake".into(), ..Default::default() };
        Box::leak(Box::new(External {
            dir: dir.to_path_buf(),
            command: "hook.sh".into(),
            args: vec![],
            protocol: 1,
            builds: vec![],
            builds_setting: String::new(),
            config_schema: None,
            manifest,
        }))
    }

    #[cfg(unix)]
    fn spec(hook: &'static External, stage: Stage, project: &Path) -> JobSpec {
        JobSpec {
            hook,
            stage,
            project_root: project.to_path_buf(),
            title: "Game".into(),
            version: String::new(),
            settings: toml::Table::new(),
            builds: vec![],
            reuse: None,
            buildable: vec![],
            bin_dir: project.to_path_buf(),
            authorized: false,
            rex_token: None,
        }
    }

    #[cfg(unix)]
    fn wait(job: &mut JobHandle) -> JobRecord {
        let t = Instant::now();
        loop {
            if let Some(r) = job.poll() {
                return r;
            }
            assert!(t.elapsed() < Duration::from_secs(20), "job {:?} didn't finish; progress {:?}; log {:?}", job.record.stage, job.progress, job.log);
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// One test drives the job runner end to end (records go to a temp folder).
    #[cfg(unix)]
    #[test]
    fn staged_jobs_stream_events_record_results_and_cancel() {
        let _serial = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let root = tempfile::tempdir().unwrap();
        *TEST_ROOT.lock().unwrap() = Some(root.path().to_path_buf());
        let project = root.path().join("project");
        std::fs::create_dir_all(&project).unwrap();

        // A Hook that reports progress, a check, a log line and a confirmed build.
        let ok = fake_hook(
            &root.path().join("ok"),
            r#"#!/bin/sh
test "$1" = "upload" || exit 3
test "$2" = "--request" || exit 4
grep -q '"authorized": false' "$3" || exit 5
echo '{"type":"progress","message":"Uploading to the platform…","fraction":0.5}'
echo '{"type":"check","id":"app","section":"application","label":"App ID","status":"ready"}'
echo 'plain line password=hunter22'
echo '{"type":"result","ok":true,"message":"Your build is ready for review.","platform_build":"4242"}'
"#,
        );
        let mut job = start(spec(ok, Stage::Upload, &project)).unwrap();
        let r = wait(&mut job);
        assert_eq!(r.status, JobStatus::Succeeded, "{r:?}");
        assert_eq!(r.platform_build.as_deref(), Some("4242"));
        assert_eq!(r.checks.len(), 1);
        let log = std::fs::read_to_string(r.work_dir.join("log.txt")).unwrap();
        assert!(log.contains("password= ***") || log.contains("password=***"), "{log}");
        assert!(!log.contains("hunter22"));

        // A failing Hook is reported, not trusted.
        let bad = fake_hook(&root.path().join("bad"), "#!/bin/sh
echo 'boom' >&2
exit 7
");
        let r = wait(&mut start(spec(bad, Stage::Validate, &project)).unwrap());
        assert_eq!(r.status, JobStatus::Failed);

        // Cancelling closes stdin: a well-behaved Hook stops on its own.
        let polite = fake_hook(&root.path().join("polite"), "#!/bin/sh
cat > /dev/null
exit 0
");
        let mut job = start(spec(polite, Stage::Upload, &project)).unwrap();
        std::thread::sleep(Duration::from_millis(200));
        job.cancel();
        assert_eq!(wait(&mut job).status, JobStatus::Cancelled);

        // One that ignores it is killed after the grace period.
        let stubborn = fake_hook(&root.path().join("stubborn"), "#!/bin/sh
trap '' TERM
sleep 30
");
        let mut job = start(spec(stubborn, Stage::Upload, &project)).unwrap();
        std::thread::sleep(Duration::from_millis(200));
        let t = Instant::now();
        job.cancel();
        assert_eq!(wait(&mut job).status, JobStatus::Cancelled);
        assert!(t.elapsed() < Duration::from_secs(10));

        // History survives a restart; anything left running becomes interrupted.
        let mut stale = history("fake", None)[0].clone();
        stale.id = "0-stale".into();
        stale.status = JobStatus::Running;
        stale.started_at = 0;
        save_record(&stale);
        let h = history("fake", None);
        assert_eq!(h.len(), 5);
        assert_eq!(h.last().unwrap().status, JobStatus::Interrupted);
        *TEST_ROOT.lock().unwrap() = None;
    }

    /// The Steam panel's long help and readiness text wraps inside the Export
    /// dialog instead of widening it (it used to push the dialog off screen).
    #[test]
    fn the_panel_never_grows_wider_than_the_dialog() {
        let _serial = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let root = tempfile::tempdir().unwrap();
        *TEST_ROOT.lock().unwrap() = Some(root.path().to_path_buf());
        let hook_dir = root.path().join("steam");
        std::fs::create_dir_all(hook_dir.join("schemas")).unwrap();
        std::fs::write(hook_dir.join("schemas/config.toml"), include_str!("../../hook/steam/schemas/config.toml")).unwrap();
        let manifest = kit_hook_sdk::HookManifest::parse(include_str!("../../hook/steam/hook.toml")).unwrap();
        let external: &'static External = Box::leak(Box::new(External {
            dir: hook_dir.clone(),
            command: "bin/x/kit-hook-steam".into(),
            args: vec![],
            protocol: 1,
            builds: vec!["windows".into(), "linux".into()],
            builds_setting: "platforms.targets".into(),
            config_schema: Some(hook_dir.join("schemas/config.toml")),
            manifest,
        }));
        let platform = crate::export::platform("steam").unwrap();
        let mut ed = Editor::new();
        ed.create_project(&root.path().join("project")).unwrap();
        let mut st = HookPanel::default();
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        let long = "A very long readiness explanation that keeps going and going so it must wrap onto several lines instead of stretching the dialog sideways beyond its frame. ".repeat(3);
        for tab in [Tab::Settings, Tab::Readiness, Tab::History] {
            let mut width = 0.0;
            for _ in 0..3 {
                let mut out = ctx.run_ui(Default::default(), |ui| {
                    st.tab = tab;
                    if tab != Tab::Settings && st.history.is_empty() {
                        st.history.push(JobRecord {
                            id: "1".into(),
                            hook: "steam".into(),
                            stage: Stage::Validate,
                            project: "P".into(),
                            started_at: 1,
                            finished_at: Some(2),
                            status: JobStatus::Succeeded,
                            message: long.clone(),
                            details: long.clone(),
                            platform_build: None,
                            url: None,
                            checks: vec![CheckRecord {
                                id: "c".into(),
                                section: "store".into(),
                                label: "Content survey and disclosures with an unusually long label".into(),
                                status: CheckStatus::RequiresPlatform,
                                detail: long.clone(),
                                fulfilment: Fulfilment::Manual,
                                field: Some("store.about".into()),
                                url: Some("https://partner.steamgames.com/doc".into()),
                            }],
                            artifacts: vec![],
                            builds: BTreeMap::new(),
                            settings_hash: String::new(),
                            work_dir: root.path().into(),
                            need: None,
                        });
                    }
                    let r = ui.allocate_ui(egui::vec2(560.0, 4000.0), |ui| {
                        ui.set_max_width(560.0);
                        panel(ui, &mut ed, &mut st, &platform, external);
                    });
                    width = r.response.rect.width();
                });
                out.textures_delta.clear();
            }
            assert!(width <= 560.5, "{tab:?} tab is {width} wide");
        }
        *TEST_ROOT.lock().unwrap() = None;
    }
}
