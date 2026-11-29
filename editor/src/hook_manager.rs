//! Hook Manager (the `kit.hook-manager` Circuit's window): find, install,
//! update and remove platform Hooks for this user.
//!
//! Hooks install per user (never inside a project), atomically, after the
//! package's checksum and publisher signature are verified; nothing in the
//! package runs during installation. A Hook's project settings
//! (`hooks.settings.toml`) are never touched by installing or removing it.
//! Network work runs on a background thread.

use std::sync::mpsc::{Receiver, Sender, channel};

use egui::{CornerRadius, Frame, Id, Margin, RichText, Stroke};
use kit_circuit::hooks::{self, InstalledHook};
use kit_circuit::registry::{ApiError, Client, Hook, HookQuery, HookRelease, api_base};
use semver::Version;

use crate::state::Editor;
use crate::theme::*;

enum Msg {
    Listed(Result<Vec<Hook>, ApiError>),
    Releases(String, Result<Vec<HookRelease>, ApiError>),
    Progress(String, f32),
    Finished(Result<String, String>),
}

pub struct HookManager {
    pub open: bool,
    search: String,
    list: Option<Result<Vec<Hook>, ApiError>>,
    releases: std::collections::HashMap<String, Result<Vec<HookRelease>, ApiError>>,
    installed: Vec<InstalledHook>,
    selected: Option<String>,
    job: Option<(String, f32)>,
    result: Option<Result<String, String>>,
    confirm_remove: Option<String>,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
}

impl Default for HookManager {
    fn default() -> Self {
        let (tx, rx) = channel();
        Self {
            open: false,
            search: String::new(),
            list: None,
            releases: Default::default(),
            installed: Vec::new(),
            selected: None,
            job: None,
            result: None,
            confirm_remove: None,
            tx,
            rx,
        }
    }
}

fn token() -> Option<String> {
    crate::export::config_dir().and_then(|d| kit_rex::TokenStore::new(d.join("rex_token")).load())
}

fn client() -> Client {
    Client::new(api_base(), token())
}

fn hook_manager_version(ed: &Editor) -> Option<Version> {
    let root = ed.project.as_ref()?.root().to_path_buf();
    kit_circuit::install::installed(&root)
        .ok()?
        .into_iter()
        .find(|i| i.lock.id == "kit.hook-manager")
        .and_then(|i| Version::parse(&i.lock.version).ok())
}

impl HookManager {
    pub fn show(&mut self, ed: &mut Editor) {
        if ed.project.is_none() {
            ed.notify("Open or create a project first (Project menu)");
            return;
        }
        self.open = true;
        self.result = None;
        self.refresh_installed();
        self.fetch_list();
    }

    fn refresh_installed(&mut self) {
        self.installed = hooks::user_root().map(|r| hooks::installed(&r)).unwrap_or_default();
    }

    fn fetch_list(&mut self) {
        self.list = None;
        let tx = self.tx.clone();
        let q = HookQuery { search: self.search.clone(), platform: None, page: 1 };
        std::thread::spawn(move || {
            let _ = tx.send(Msg::Listed(client().list_hooks(&q).map(|p| p.hooks)));
        });
    }

    fn fetch_releases(&mut self, id: &str) {
        if self.releases.contains_key(id) {
            return;
        }
        let (tx, id) = (self.tx.clone(), id.to_owned());
        std::thread::spawn(move || {
            let r = client().hook_releases(&id);
            let _ = tx.send(Msg::Releases(id, r));
        });
    }

    fn poll(&mut self) {
        while let Ok(m) = self.rx.try_recv() {
            match m {
                Msg::Listed(r) => self.list = Some(r),
                Msg::Releases(id, r) => {
                    self.releases.insert(id, r);
                }
                Msg::Progress(t, f) => self.job = Some((t, f)),
                Msg::Finished(r) => {
                    self.job = None;
                    self.result = Some(r);
                    self.refresh_installed();
                    crate::hooks::reload();
                }
            }
        }
    }

    fn start_install(&mut self, hook: &Hook, release: &HookRelease, manager: Option<Version>) {
        let Some(root) = hooks::user_root() else {
            self.result = Some(Err("This computer has no Kit settings folder.".into()));
            return;
        };
        let tx = self.tx.clone();
        let (hook, release) = (hook.clone(), release.clone());
        self.job = Some((format!("Installing {} Hook…", hook.name), 0.0));
        self.result = None;
        std::thread::spawn(move || {
            let c = client();
            let version = release.summary.version.clone();
            let mut last = 0.0f32;
            let bytes = match c.download_hook(&hook.id, &version, |done, total| {
                let f = if total > 0 { done as f32 / total as f32 } else { 0.0 };
                if f - last > 0.02 {
                    last = f;
                    let _ = tx.send(Msg::Progress(format!("Downloading {} {version}…", hook.name), f * 0.8));
                }
            }) {
                Ok(b) => b,
                Err(e) => {
                    let why = friendly(&e);
                    let _ = tx.send(Msg::Finished(Err(why)));
                    return;
                }
            };
            let _ = tx.send(Msg::Progress(format!("Verifying {} {version}…", hook.name), 0.9));
            let source = c.hook_download_url(&hook.id, &version);
            let r = hooks::install(
                &root,
                &release.release,
                &bytes,
                &hook.publisher.keys,
                &source,
                &kit_circuit::manifest::kit_version(),
                manager.as_ref(),
            )
            .map(|()| format!("{} {version} is installed. Its platform now appears in Export.", hook.name))
            .map_err(|e| format!("{e:#}. Nothing was changed."));
            let _ = tx.send(Msg::Finished(r));
        });
    }
}

/// A message for the developer that never names servers or addresses.
fn friendly(e: &ApiError) -> String {
    if e.needs_sign_in() {
        "Your Kit sign-in is missing or expired. Sign in and try again.".into()
    } else if e.status == 0 {
        "Kit couldn't connect. Check your internet connection and try again.".into()
    } else if e.status == 404 {
        "That Hook isn't available right now.".into()
    } else {
        "Something went wrong on Kit's side. Try again in a moment.".into()
    }
}

fn newest_compatible<'a>(releases: &'a [HookRelease], manager: Option<&Version>) -> Option<&'a HookRelease> {
    let kit = kit_circuit::manifest::kit_version();
    releases
        .iter()
        .filter(|r| !r.summary.yanked && hooks::incompatibility(&r.release.manifest, &kit, manager).is_none())
        .max_by(|a, b| {
            let v = |r: &HookRelease| Version::parse(&r.summary.version).unwrap_or(Version::new(0, 0, 0));
            v(a).cmp(&v(b))
        })
}

pub fn window(ctx: &egui::Context, ed: &mut Editor, hm: &mut HookManager) {
    if !hm.open {
        return;
    }
    hm.poll();
    if hm.job.is_some() || hm.list.is_none() {
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    }
    let mut open = hm.open;
    egui::Window::new(RichText::new("Hook Manager").strong())
        .id(Id::new("hook_manager"))
        .open(&mut open)
        .default_size([760.0, 500.0])
        .resizable(false)
        .collapsible(false)
        .frame(
            Frame::new()
                .fill(DIALOG_BG())
                .stroke(Stroke::new(1.0, DIALOG_BORDER()))
                .corner_radius(CornerRadius::same(crate::theme::radius::DIALOG))
                .inner_margin(Margin::same(18)),
        )
        .show(ctx, |ui| body(ui, ed, hm));
    hm.open = open;
}

fn body(ui: &mut egui::Ui, ed: &mut Editor, hm: &mut HookManager) {
    let enabled = ed.project.as_ref().is_some_and(|p| crate::hooks::hook_manager_enabled(p.root()));
    if !enabled {
        ui.label(RichText::new("Hooks connect your game to platforms like Steam.").color(LABEL()));
        ui.label(
            RichText::new("Install and enable the Hook Manager Circuit for this project (Project → Circuit Manager) to use them.")
                .size(12.0)
                .color(MUTED()),
        );
        return;
    }
    let manager = hook_manager_version(ed);
    ui.horizontal(|ui| {
        let r = ui.add(egui::TextEdit::singleline(&mut hm.search).hint_text("Search Hooks").desired_width(240.0));
        if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            hm.fetch_list();
        }
        if ui.button("Refresh").clicked() {
            hm.releases.clear();
            hm.fetch_list();
            hm.refresh_installed();
        }
        if token().is_none() {
            ui.label(RichText::new("Sign in to Kit (Rex → Sign in) to download Hooks.").size(11.0).color(WARN()));
        }
    });
    if let Some((text, f)) = &hm.job {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(RichText::new(text).size(12.0).color(LABEL()));
        });
        ui.add(egui::ProgressBar::new(*f).desired_height(6.0));
    }
    match &hm.result {
        Some(Ok(t)) => {
            ui.label(RichText::new(format!("✔ {t}")).size(12.0).color(AXIS_Y()));
        }
        Some(Err(t)) => {
            ui.label(RichText::new(format!("✖ {t}")).size(12.0).color(ERROR()));
        }
        None => {}
    }
    ui.separator();
    // Rows: catalog plus hand-installed Hooks the catalog doesn't know.
    let mut rows: Vec<(String, String, Option<Hook>)> = Vec::new();
    match &hm.list {
        None => {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new("Loading Hooks…").color(MUTED()));
            });
        }
        Some(Err(e)) => {
            ui.label(RichText::new(format!("Couldn't load Hooks. {}", friendly(e))).size(12.0).color(WARN()));
        }
        Some(Ok(list)) => rows.extend(list.iter().map(|h| (h.id.clone(), h.name.clone(), Some(h.clone())))),
    }
    for i in &hm.installed {
        if !rows.iter().any(|(id, ..)| *id == i.manifest.id) {
            rows.push((i.manifest.id.clone(), i.manifest.name.clone(), None));
        }
    }
    ui.columns(2, |cols| {
        egui::ScrollArea::vertical().id_salt("hook_list").max_height(360.0).show(&mut cols[0], |ui| {
            for (id, name, hook) in &rows {
                let installed = hm.installed.iter().find(|i| &i.manifest.id == id);
                let status = match (installed, hook.as_ref().and_then(|h| h.latest.as_ref())) {
                    (Some(i), Some(latest)) if Version::parse(&latest.version).ok() > Version::parse(&i.manifest.version).ok() => {
                        format!("Update {}", latest.version)
                    }
                    (Some(i), _) if i.receipt.is_none() => format!("{} · installed manually", i.manifest.version),
                    (Some(i), _) => format!("{} · installed", i.manifest.version),
                    (None, Some(latest)) => latest.version.clone(),
                    (None, None) => "No releases yet".into(),
                };
                let selected = hm.selected.as_deref() == Some(id.as_str());
                let r = ui.selectable_label(selected, format!("{name}   {status}"));
                if r.clicked() {
                    hm.selected = Some(id.clone());
                    hm.confirm_remove = None;
                }
            }
        });
        let ui = &mut cols[1];
        let Some(id) = hm.selected.clone() else {
            ui.label(RichText::new("Select a Hook.").color(MUTED()));
            return;
        };
        let hook = rows.iter().find(|(i, ..)| *i == id).and_then(|(_, _, h)| h.clone());
        let installed = hm.installed.iter().find(|i| i.manifest.id == id).cloned();
        if let Some(h) = &hook {
            hm.fetch_releases(&h.id);
        }
        detail(ui, hm, &id, hook.as_ref(), installed.as_ref(), manager);
    });
}

fn detail(
    ui: &mut egui::Ui,
    hm: &mut HookManager,
    id: &str,
    hook: Option<&Hook>,
    installed: Option<&InstalledHook>,
    manager: Option<Version>,
) {
    let releases = hook.and_then(|h| hm.releases.get(&h.id)).and_then(|r| r.as_ref().ok()).cloned().unwrap_or_default();
    let newest = newest_compatible(&releases, manager.as_ref()).cloned();
    let manifest = newest.as_ref().map(|r| r.release.manifest.clone()).or_else(|| installed.map(|i| i.manifest.clone()));
    let name = hook.map(|h| h.name.clone()).or_else(|| manifest.as_ref().map(|m| m.name.clone())).unwrap_or_else(|| id.to_owned());
    ui.label(RichText::new(&name).size(15.0).strong().color(TEXT_STRONG()));
    if let Some(h) = hook {
        ui.label(RichText::new(&h.description).size(12.0).color(LABEL()));
        let verified = if h.publisher.verified { " ✔" } else { "" };
        ui.label(RichText::new(format!("By {}{verified}", h.publisher.name)).size(11.0).color(MUTED()));
    }
    if let Some(m) = &manifest {
        ui.add_space(4.0);
        if !m.platforms.is_empty() {
            ui.label(RichText::new(format!("Runs on: {}", m.platforms.join(", "))).size(11.0).color(MUTED()));
        }
        if !m.permissions.is_empty() {
            crate::widgets::section_label(ui, "PERMISSIONS");
            for p in &m.permissions {
                let text = match p.reason() {
                    Some(r) => format!("{} — {r}", p.id()),
                    None => p.id().to_owned(),
                };
                ui.label(RichText::new(text).size(11.0).color(LABEL()));
            }
        }
        let actions = &m.capabilities.publishing.actions;
        if !actions.is_empty() {
            crate::widgets::section_label(ui, "WHAT IT CAN DO");
            for a in actions {
                let how = match a.mode {
                    kit_hook_sdk::PublishingMode::OfficialApi => "official API",
                    kit_hook_sdk::PublishingMode::OfficialCommand => "official tool",
                    kit_hook_sdk::PublishingMode::LocalPreparation => "prepared locally",
                    kit_hook_sdk::PublishingMode::GuidedAction => "you finish it on the platform's site",
                    kit_hook_sdk::PublishingMode::Unsupported => "not supported",
                };
                ui.label(RichText::new(format!("• {} ({how})", a.description)).size(11.0).color(LABEL()));
            }
        }
        if !m.optional_dependencies.is_empty() {
            crate::widgets::section_label(ui, "YOU PROVIDE");
            for d in &m.optional_dependencies {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("• {}", if d.description.is_empty() { &d.id } else { &d.description })).size(11.0).color(LABEL()));
                    if let Some(url) = &d.url {
                        if ui.small_button("↗").clicked() {
                            crate::export::open_url(url);
                        }
                    }
                });
            }
        }
    }
    ui.add_space(8.0);
    let busy = hm.job.is_some();
    let signed_in = token().is_some();
    ui.horizontal(|ui| {
        match (&newest, installed) {
            (Some(rel), Some(i)) if Version::parse(&rel.summary.version).ok() > Version::parse(&i.manifest.version).ok() => {
                if ui.add_enabled(!busy && signed_in, egui::Button::new(format!("Update to {}", rel.summary.version))).clicked() {
                    hm.start_install(hook.unwrap(), rel, manager.clone());
                }
            }
            (Some(rel), None) => {
                if ui.add_enabled(!busy && signed_in, egui::Button::new(format!("Install {}", rel.summary.version))).clicked() {
                    hm.start_install(hook.unwrap(), rel, manager.clone());
                }
            }
            (None, None) if !releases.is_empty() => {
                ui.label(RichText::new("No release is compatible with this Kit.").size(11.0).color(WARN()));
            }
            _ => {}
        }
        if let Some(i) = installed {
            if i.receipt.is_some() {
                if hm.confirm_remove.as_deref() == Some(id) {
                    if ui.add_enabled(!busy, egui::Button::new(RichText::new("Remove now").color(ERROR()))).clicked() {
                        let r = hooks::user_root()
                            .ok_or_else(|| anyhow::anyhow!("no Kit settings folder"))
                            .and_then(|root| hooks::uninstall(&root, id))
                            .map(|()| format!("{name} was removed. Project settings for it are kept."))
                            .map_err(|e| format!("{e:#}"));
                        hm.result = Some(r);
                        hm.confirm_remove = None;
                        hm.refresh_installed();
                        crate::hooks::reload();
                    }
                    if ui.button("Keep").clicked() {
                        hm.confirm_remove = None;
                    }
                } else if ui.add_enabled(!busy, egui::Button::new("Remove")).clicked() {
                    hm.confirm_remove = Some(id.to_owned());
                }
            } else {
                ui.label(RichText::new("Installed manually; remove it the same way.").size(10.5).color(MUTED()));
            }
        }
    });
}
