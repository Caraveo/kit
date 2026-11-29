//! Kit editor: a native Rust scene editor with a Vulkan viewport.
//!
//! The viewport renders the scene with `kit_render` into an offscreen image
//! that egui shows as a rounded panel, styled after Dimension.

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod camera;
mod canvas;
mod cinematic_ui;
mod circuit_manager;
mod circuit_ui;
mod code;
mod controls;
mod diagram_view;
mod export;
mod export_wizard;
mod gizmos;
mod hooks;
mod markdown;
mod mcp;
mod mcp_clients;
mod model_import;
mod move_gizmo;
mod native_circuit;
mod new_project;
mod preview;
mod publish;
mod rex_panel;
mod rigg_mode;
mod rigg_timeline;
mod settings;
mod state;
mod stitched_terrain;
mod templates;
mod terrain_tools;
mod theme;
mod ui;
#[cfg(test)]
mod ui_tests;
mod widgets;

use anyhow::{Context, Result};
use egui_ash_renderer::{DynamicRendering, Options, RenderMode};
use kit::graphics::{Gfx, Image, Presenter, vk};
use kit::render::{Renderer, Target, View};
use raw_window_handle::{HasDisplayHandle, HasWindowHandle};
use state::Editor;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use ui::{PopupKind, Request, UiState};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, MouseButton, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::{Window, WindowId};

const VIEWPORT_FORMAT: vk::Format = vk::Format::R8G8B8A8_SRGB;

/// The offscreen image the scene is rendered into, shown by egui.
struct ViewportTarget {
    image: Option<Image>,
    layout: vk::DescriptorSetLayout,
    pool: vk::DescriptorPool,
    sampler: vk::Sampler,
    set: vk::DescriptorSet,
    tex: Option<egui::TextureId>,
    size: [u32; 2],
}

impl ViewportTarget {
    fn new(gfx: &Gfx) -> Result<Self> {
        let layout = egui_ash_renderer::vulkan::create_vulkan_descriptor_set_layout(&gfx.device)?;
        unsafe {
            let pool = gfx.device.create_descriptor_pool(
                &vk::DescriptorPoolCreateInfo::default().max_sets(1).pool_sizes(&[vk::DescriptorPoolSize {
                    ty: vk::DescriptorType::COMBINED_IMAGE_SAMPLER,
                    descriptor_count: 1,
                }]),
                None,
            )?;
            let set = gfx.device.allocate_descriptor_sets(
                &vk::DescriptorSetAllocateInfo::default().descriptor_pool(pool).set_layouts(&[layout]),
            )?[0];
            let sampler = gfx.device.create_sampler(
                &vk::SamplerCreateInfo::default()
                    .mag_filter(vk::Filter::LINEAR)
                    .min_filter(vk::Filter::LINEAR)
                    .address_mode_u(vk::SamplerAddressMode::CLAMP_TO_EDGE)
                    .address_mode_v(vk::SamplerAddressMode::CLAMP_TO_EDGE)
                    .address_mode_w(vk::SamplerAddressMode::CLAMP_TO_EDGE),
                None,
            )?;
            Ok(Self { image: None, layout, pool, sampler, set, tex: None, size: [0, 0] })
        }
    }

    /// (Re)create the image at `size`. Returns true when the image is new and
    /// must be transitioned from UNDEFINED.
    fn ensure(
        &mut self,
        gfx: &Gfx,
        egui: &mut egui_ash_renderer::Renderer<egui_ash_renderer::allocator::GpuAllocator>,
        size: [u32; 2],
    ) -> Result<bool> {
        let size = [size[0].clamp(1, 8192), size[1].clamp(1, 8192)];
        if self.image.is_some() && self.size == size {
            return Ok(false);
        }
        gfx.wait_idle();
        if let Some(mut old) = self.image.take() {
            old.destroy(gfx);
        }
        let image = Image::new(
            gfx,
            vk::Extent2D { width: size[0], height: size[1] },
            VIEWPORT_FORMAT,
            vk::ImageUsageFlags::COLOR_ATTACHMENT | vk::ImageUsageFlags::SAMPLED,
            vk::SampleCountFlags::TYPE_1,
            "viewport",
        )?;
        let info = [vk::DescriptorImageInfo::default()
            .sampler(self.sampler)
            .image_view(image.view)
            .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)];
        unsafe {
            gfx.device.update_descriptor_sets(
                &[vk::WriteDescriptorSet::default()
                    .dst_set(self.set)
                    .dst_binding(0)
                    .descriptor_type(vk::DescriptorType::COMBINED_IMAGE_SAMPLER)
                    .image_info(&info)],
                &[],
            );
        }
        if self.tex.is_none() {
            self.tex = Some(egui.add_user_texture(self.set));
        }
        self.image = Some(image);
        self.size = size;
        Ok(true)
    }

    fn destroy(&mut self, gfx: &Gfx) {
        if let Some(mut i) = self.image.take() {
            i.destroy(gfx);
        }
        unsafe {
            gfx.device.destroy_sampler(self.sampler, None);
            gfx.device.destroy_descriptor_pool(self.pool, None);
            gfx.device.destroy_descriptor_set_layout(self.layout, None);
        }
    }
}

/// Copy the swapchain image into a host-visible buffer (image stays in COLOR_ATTACHMENT_OPTIMAL).
fn record_capture(
    gfx: &Gfx,
    cmd: vk::CommandBuffer,
    image: vk::Image,
    extent: vk::Extent2D,
) -> Result<kit::graphics::Buffer> {
    let size = (extent.width * extent.height * 4) as u64;
    let buf = kit::graphics::Buffer::new(
        gfx,
        size,
        vk::BufferUsageFlags::TRANSFER_DST,
        kit::graphics::MemoryLocation::GpuToCpu,
        "capture",
    )?;
    gfx.image_barrier(
        cmd,
        image,
        vk::ImageAspectFlags::COLOR,
        vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
        vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
        (vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT, vk::AccessFlags::COLOR_ATTACHMENT_WRITE),
        (vk::PipelineStageFlags::TRANSFER, vk::AccessFlags::TRANSFER_READ),
    );
    let region = vk::BufferImageCopy::default()
        .image_subresource(
            vk::ImageSubresourceLayers::default().aspect_mask(vk::ImageAspectFlags::COLOR).layer_count(1),
        )
        .image_extent(vk::Extent3D { width: extent.width, height: extent.height, depth: 1 });
    unsafe {
        gfx.device.cmd_copy_image_to_buffer(cmd, image, vk::ImageLayout::TRANSFER_SRC_OPTIMAL, buf.buffer, &[region]);
    }
    gfx.image_barrier(
        cmd,
        image,
        vk::ImageAspectFlags::COLOR,
        vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
        vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
        (vk::PipelineStageFlags::TRANSFER, vk::AccessFlags::TRANSFER_READ),
        (vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT, vk::AccessFlags::COLOR_ATTACHMENT_WRITE),
    );
    Ok(buf)
}

struct Gpu {
    window: Arc<Window>,
    egui_state: egui_winit::State,
    egui_renderer: egui_ash_renderer::Renderer<egui_ash_renderer::allocator::GpuAllocator>,
    renderer: Renderer,
    viewport: ViewportTarget,
    viewport_fresh: bool,
    /// Picture-in-picture view through the selected camera.
    preview: ViewportTarget,
    preview_fresh: bool,
    presenter: Presenter,
    gfx: Gfx,
}

struct PopupGpu {
    kind: PopupKind,
    window: Arc<Window>,
    cursor_pos: [f64; 2],
    egui_ctx: egui::Context,
    egui_state: egui_winit::State,
    egui_renderer: egui_ash_renderer::Renderer<egui_ash_renderer::allocator::GpuAllocator>,
    presenter: Presenter,
}

/// Debug/automation options (used for docs screenshots and smoke tests).
#[derive(Default)]
struct Automation {
    screenshot: Option<PathBuf>,
    frames: u32,
    select: Option<String>,
    script: Option<String>,
    play: bool,
    canvas: bool,
    /// Open the Diagram view.
    diagram: bool,
    /// Open Rex.
    rex: bool,
    /// Rig mode for the selection ("fit", "pose" or "weights").
    rig: Option<String>,
    /// Open the Rename dialog for this asset (screenshots).
    rename: Option<String>,
    /// Ask Rex this (in `rex_mode`) once connected.
    rex_ask: Option<String>,
    rex_mode: Option<String>,
    settings: bool,
    new_script: bool,
    terrain: bool,
    /// Export the project into this folder without opening a window, then exit.
    export: Option<PathBuf>,
    /// Open the Export wizard (for screenshots).
    wizard: bool,
    /// Platform for `--export` (default: this computer's).
    platform: Option<String>,
    /// `--protect standard|signed|encrypted` for `--export`.
    protect: Option<String>,
    /// `--key <file>`: the publisher key for protected exports.
    key: Option<PathBuf>,
    /// `--new-key <file>`: create a publisher key there and exit.
    new_key: Option<PathBuf>,
    /// Force the light (Some(true)) or dark (Some(false)) theme without saving it.
    light: Option<bool>,
    frame_count: u32,
}

struct EditorApp {
    auto: Automation,
    editor: Editor,
    ui: UiState,
    egui_ctx: egui::Context,
    gpu: Option<Gpu>,
    popups: Vec<PopupGpu>,
    last: Instant,
    fps_acc: (f32, u32),
    startup_project: Option<PathBuf>,
    error: Option<anyhow::Error>,
    title: String,
    /// What the window's pointer is set to (scripts can lock / hide it).
    pointer: kit::engine::winit_input::Pointer,
    mcp: Option<mcp::McpProcess>,
}

// ------------------------------------------------------------- recent projects

fn config_dir() -> Option<PathBuf> {
    export::config_dir()
}

#[allow(dead_code)]
fn config_dir_old() -> Option<PathBuf> {
    if cfg!(windows) {
        std::env::var_os("APPDATA").map(|p| PathBuf::from(p).join("Kit"))
    } else if cfg!(target_os = "macos") {
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/Application Support/Kit"))
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
            .map(|p| p.join("kit"))
    }
}

fn load_recent() -> Vec<PathBuf> {
    let Some(f) = config_dir().map(|d| d.join("recent.txt")) else { return Vec::new() };
    std::fs::read_to_string(f)
        .unwrap_or_default()
        .lines()
        .map(PathBuf::from)
        .filter(|p| p.join(kit::resource::PROJECT_FILE).is_file())
        .collect()
}

fn remember(recent: &mut Vec<PathBuf>, path: &Path) {
    let p = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    recent.retain(|r| *r != p);
    recent.insert(0, p);
    recent.truncate(10);
    if let Some(dir) = config_dir() {
        let _ = std::fs::create_dir_all(&dir);
        let text: Vec<String> = recent.iter().map(|p| p.display().to_string()).collect();
        let _ = std::fs::write(dir.join("recent.txt"), text.join("\n"));
    }
}

fn user_projects_dir() -> PathBuf {
    let home =
        std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from).unwrap_or_default();
    let docs = home.join("Documents");
    if docs.is_dir() { docs.join("Kit Projects") } else { home.join("Kit Projects") }
}

/// The bundled example project, wherever this build keeps it.
fn bundled_example() -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("examples/hello"));
            candidates.push(dir.join("../share/kit/examples/hello"));
            candidates.push(dir.join("../Resources/examples/hello"));
        }
    }
    candidates.push(Path::new(env!("CARGO_MANIFEST_DIR")).join("../examples/hello"));
    candidates.into_iter().find(|p| p.join(kit::resource::PROJECT_FILE).is_file())
}

fn copy_dir(from: &Path, to: &Path) -> Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let p = entry.path();
        let dest = to.join(entry.file_name());
        if p.is_dir() {
            copy_dir(&p, &dest)?;
        } else {
            std::fs::copy(&p, &dest)?;
        }
    }
    Ok(())
}

/// The Kit logo for the window, taskbar and dock.
fn app_icon() -> Option<winit::window::Icon> {
    let img = image::load_from_memory(include_bytes!("../../packaging/icons/kit-256.png")).ok()?.into_rgba8();
    let (w, h) = img.dimensions();
    winit::window::Icon::from_rgba(img.into_raw(), w, h).ok()
}

impl EditorApp {
    fn popup_size(kind: PopupKind) -> ((u32, u32), (u32, u32)) {
        match kind {
            // These match the egui window/modal content widths plus their
            // frame margins. Keep the native surface from adding blank space
            // around the prompt.
            PopupKind::NewAsset => ((404, 220), (380, 190)),
            PopupKind::RenameAsset => ((484, 250), (450, 220)),
            PopupKind::DeleteAsset => ((464, 220), (430, 190)),
            PopupKind::Settings => ((560, 720), (480, 600)),
            PopupKind::Circuits => ((860, 620), (780, 520)),
            PopupKind::CircuitSettings => ((560, 600), (480, 500)),
            PopupKind::Publish => ((700, 760), (620, 640)),
            PopupKind::Export => ((640, 700), (580, 600)),
            PopupKind::NewProject => ((638, 620), (590, 520)),
            PopupKind::Help => ((428, 520), (390, 460)),
        }
    }

    fn create_popup(&self, event_loop: &ActiveEventLoop, gfx: &Gfx, kind: PopupKind) -> Result<PopupGpu> {
        let ((width, height), (min_width, min_height)) = Self::popup_size(kind);
        let attributes = Window::default_attributes()
            .with_title("Kit")
            .with_transparent(true)
            .with_decorations(false)
            .with_resizable(false)
            .with_inner_size(LogicalSize::new(width, height))
            .with_min_inner_size(LogicalSize::new(min_width, min_height))
            .with_window_icon(app_icon());
        #[cfg(target_os = "linux")]
        let attributes = winit::platform::wayland::WindowAttributesExtWayland::with_name(
            attributes,
            "io.github.caraveo.Kit",
            "kit-editor-popup",
        );
        let window = Arc::new(event_loop.create_window(attributes)?);
        let display = window.display_handle()?.as_raw();
        let surface = gfx.create_surface(display, window.window_handle()?.as_raw())?;
        let size = window.inner_size();
        let presenter = Presenter::new_transparent(gfx, surface, size.width, size.height, true)?;
        let egui_renderer = egui_ash_renderer::Renderer::with_gpu_allocator(
            gfx.allocator().clone(),
            gfx.device.clone(),
            RenderMode::DynamicRendering(DynamicRendering {
                color_attachment_format: presenter.format,
                depth_attachment_format: None,
                stencil_attachment_format: None,
            }),
            Options {
                in_flight_frames: kit::graphics::FRAMES_IN_FLIGHT,
                enable_depth_test: false,
                enable_depth_write: false,
                srgb_framebuffer: true,
            },
        )?;
        let egui_ctx = egui::Context::default();
        theme::apply(&egui_ctx);
        theme::set_light(&egui_ctx, theme::is_light());
        let egui_state = egui_winit::State::new(
            egui_ctx.clone(),
            egui::ViewportId::ROOT,
            &*window,
            Some(window.scale_factor() as f32),
            None,
            Some(4096),
        );
        Ok(PopupGpu { kind, window, cursor_pos: [0.0, 0.0], egui_ctx, egui_state, egui_renderer, presenter })
    }

    fn sync_popup(&mut self, event_loop: &ActiveEventLoop) -> Result<()> {
        let wanted = ui::popup_kinds(&self.ui, &self.editor);
        let missing: Vec<_> =
            wanted.iter().copied().filter(|kind| !self.popups.iter().any(|popup| popup.kind == *kind)).collect();
        let mut created = Vec::new();
        {
            let Some(gpu) = self.gpu.as_ref() else { return Ok(()) };
            for kind in missing {
                created.push(self.create_popup(event_loop, &gpu.gfx, kind)?);
            }
        }
        self.popups.extend(created);
        let mut keep = Vec::with_capacity(self.popups.len());
        for mut popup in self.popups.drain(..) {
            if wanted.contains(&popup.kind) {
                keep.push(popup);
            } else {
                let Some(gpu) = self.gpu.as_ref() else { continue };
                gpu.gfx.wait_idle();
                drop(popup.egui_renderer);
                popup.presenter.destroy(&gpu.gfx);
            }
        }
        self.popups = keep;
        Ok(())
    }

    fn init(&mut self, event_loop: &ActiveEventLoop) -> Result<()> {
        let attributes = Window::default_attributes()
            .with_title("Kit")
            .with_inner_size(LogicalSize::new(1480, 900))
            .with_min_inner_size(LogicalSize::new(900, 560))
            .with_window_icon(app_icon());
        #[cfg(target_os = "linux")]
        let attributes = winit::platform::wayland::WindowAttributesExtWayland::with_name(
            attributes,
            "io.github.caraveo.Kit",
            "kit-editor",
        );
        let window = Arc::new(event_loop.create_window(attributes)?);
        let display = window.display_handle()?.as_raw();
        let gfx = Gfx::new(Some(display), "Kit Editor")?;
        let surface = gfx.create_surface(display, window.window_handle()?.as_raw())?;
        let size = window.inner_size();
        let presenter = Presenter::new(&gfx, surface, size.width, size.height, true)?;
        let renderer = Renderer::new(&gfx)?;
        let egui_renderer = egui_ash_renderer::Renderer::with_gpu_allocator(
            gfx.allocator().clone(),
            gfx.device.clone(),
            RenderMode::DynamicRendering(DynamicRendering {
                color_attachment_format: presenter.format,
                depth_attachment_format: None,
                stencil_attachment_format: None,
            }),
            Options {
                in_flight_frames: kit::graphics::FRAMES_IN_FLIGHT,
                enable_depth_test: false,
                enable_depth_write: false,
                srgb_framebuffer: true,
            },
        )?;
        let egui_state = egui_winit::State::new(
            self.egui_ctx.clone(),
            egui::ViewportId::ROOT,
            &*window,
            Some(window.scale_factor() as f32),
            None,
            Some(4096),
        );
        let viewport = ViewportTarget::new(&gfx)?;
        let preview = ViewportTarget::new(&gfx)?;
        self.ui.gpu_name = gfx.device_name.clone();
        self.gpu = Some(Gpu {
            window,
            egui_state,
            egui_renderer,
            renderer,
            viewport,
            viewport_fresh: true,
            preview,
            preview_fresh: true,
            presenter,
            gfx,
        });
        if let Some(p) = self.startup_project.take() {
            self.open(&p);
        }
        if self.auto.terrain {
            let t = self.editor.spawn(state::Preset::Terrain, None);
            if let Some(mut terrain) = self.editor.app.world.get_mut::<kit::gamesys::Terrain>(t) {
                terrain.generate(4, 7.0, 0.55);
            }
            self.editor.app.world.get_mut::<kit::scene::Transform>(t).unwrap().translation.y = -0.5;
            kit::scene::propagate_transforms(&mut self.editor.app.world);
            self.editor.frame_all();
        }
        if let Some(name) = self.auto.select.clone() {
            self.editor.selected = kit::scene::find_by_name(&self.editor.app.world, &name);
            // Like clicking it in the hierarchy: bring it into view.
            self.editor.frame_selected();
        }
        if let Some(script) = self.auto.script.clone() {
            self.editor.open_script(&script);
        }
        if self.auto.play {
            self.editor.play();
        }
        self.editor.settings.canvas |= self.auto.canvas;
        self.editor.settings.diagram |= self.auto.diagram;
        self.editor.settings.rex |= self.auto.rex || self.auto.rex_ask.is_some();
        if let Some(how) = self.auto.rig.clone() {
            self.editor.settings.rig = true;
            self.ui.rigg.tool = if how == "fit" { rigg_mode::RigTool::Fit } else { rigg_mode::RigTool::Pose };
            self.ui.rigg.weights = how == "weights";
            self.ui.rigg.timeline.open = how == "animate";
        }
        if let Some(p) = self.auto.rename.clone() {
            self.ui.start_rename_for_test(&p);
        }
        if let Some(m) = self.auto.rex_mode.clone() {
            self.ui.rex.mode = m;
            self.editor.settings.rex = true;
        }
        if let Some(q) = self.auto.rex_ask.clone() {
            self.ui.rex.ask(self.auto.rex_mode.as_deref().unwrap_or("buddy"), q);
            self.ui.rex.auto_send = true;
        }
        self.editor.request_settings |= self.auto.settings;
        if self.auto.wizard {
            self.ui.export.show(&mut self.editor);
        }
        if self.auto.new_script {
            ui::begin_new_asset(&mut self.editor, &mut self.ui, ui::AssetKind::Script);
        }
        Ok(())
    }

    fn open(&mut self, path: &Path) {
        if self.ui.has_unsaved_interface() {
            self.editor.notify("Save or revert the current interface before switching projects.");
            return;
        }
        match self.editor.open_project(path) {
            Ok(()) => {
                self.ui.close_interface();
                self.ui.reset_asset_preview(&mut self.editor);
                remember(&mut self.ui.recent, path);
                self.sync_mcp();
            }
            Err(e) => self.editor.report(Err(e)),
        }

    }

    fn sync_mcp(&mut self) {
        let desired = self.editor.project.as_ref().and_then(|project| {
            let installed = kit_circuit::install::installed(project.root())
                .ok()
                .is_some_and(|circuits| circuits.iter().any(|c| c.lock.id == "kit.mcp"));
            (installed && project.config.mcp.enabled && project.config.mcp.auto_start).then(|| project.root().to_path_buf())
        });

        if let Some(process) = &mut self.mcp {
            let same_project = desired.as_deref().is_some_and(|root| process.is_for(root));
            let exited = process.exited().unwrap_or(true);
            if !same_project || exited {
                process.stopped();
                self.mcp = None;
            }
        }
        if self.mcp.is_none() {
            if let Some(root) = desired {
                match mcp::McpProcess::start(&root) {
                    Ok(process) => {
                        self.editor.notify(format!("MCP running at {}", process.address));
                        match mcp::executable().and_then(|executable| mcp_clients::install(&root, &executable)) {
                            Ok(()) => {}
                            Err(error) => self.editor.report(Err(error.context("configuring AI clients for Kit MCP"))),
                        }
                        self.mcp = Some(process);
                    }
                    Err(error) => self.editor.report(Err(error.context("starting project MCP"))),
                }
            }
        }
    }

    fn handle_requests(&mut self) {
        for req in std::mem::take(&mut self.ui.requests) {
            match req {
                Request::OpenPath(p) => self.open(&p),
                Request::OpenProject => {
                    if let Some(dir) = rfd::FileDialog::new().set_title("Open a Kit project folder").pick_folder() {
                        self.open(&dir);
                    }
                }
                Request::BrowseNewProject => {
                    if let Some(wizard) = self.ui.new_project.as_mut() {
                        if let Some(path) = rfd::FileDialog::new()
                            .set_title("Choose a parent folder for the Kit project")
                            .set_directory(&wizard.location)
                            .pick_folder()
                        {
                            wizard.select_location(&path);
                        }
                    }
                }
                Request::CreateProject(path, options) => {
                    let result = (|| -> Result<()> {
                        anyhow::ensure!(
                            !self.ui.has_unsaved_interface(),
                            "Save or revert the current interface before switching projects."
                        );
                        self.editor.save_if_dirty()?;
                        for index in 0..self.editor.scripts.len() {
                            if self.editor.scripts[index].dirty() {
                                self.editor.save_script(index);
                                anyhow::ensure!(
                                    !self.editor.scripts[index].dirty(),
                                    "Could not save {}",
                                    self.editor.scripts[index].path
                                );
                            }
                        }
                        self.editor.create_project_from(&path, &options)
                    })();
                    match result {
                        Ok(()) => {
                            self.ui.close_interface();
                            self.ui.reset_asset_preview(&mut self.editor);
                            remember(&mut self.ui.recent, &path);
                            self.ui.new_project = None;
                            self.ui.ensure_visible(&mut self.editor);
                        }
                        Err(error) => {
                            if let Some(wizard) = self.ui.new_project.as_mut() {
                                wizard.error = Some(format!("{error:#}"));
                            }
                            self.editor.report(Err(error));
                        }
                    }
                }
                Request::OpenExample => match bundled_example() {
                    Some(src) => {
                        // Work on a copy so the installed example stays pristine.
                        let dest = user_projects_dir().join("Hello Kit");
                        let result = if dest.join(kit::resource::PROJECT_FILE).is_file() {
                            Ok(())
                        } else {
                            copy_dir(&src, &dest)
                        };
                        match result {
                            Ok(()) => self.open(&dest),
                            Err(e) => self.editor.report(Err(e.context("copying the example project"))),
                        }
                    }
                    None => self.editor.notify("The example project was not found next to the editor."),
                },
                Request::ImportModels => {
                    let Some(project) = &self.editor.project else { continue };
                    let mut all: Vec<&str> = vec!["x", "kscene", "kdiagram", "xui"];
                    all.extend(kit::preview::IMAGES);
                    all.extend(kit::preview::VIDEOS);
                    all.extend(kit::preview::TEXT);
                    all.extend(kit::gamesys::SOUND_EXTENSIONS);
                    all.extend(model_import::SOURCE_EXTENSIONS);
                    if let Some(files) = rfd::FileDialog::new()
                        .set_title("Import files")
                        .set_directory(project.root())
                        .add_filter("Everything Kit can use", &all)
                        .add_filter("Sounds", kit::gamesys::SOUND_EXTENSIONS)
                        .add_filter("Images", kit::preview::IMAGES)
                        .add_filter("Videos", kit::preview::VIDEOS)
                        .add_filter("Data and Markdown", kit::preview::TEXT)
                        .add_filter("3D models", model_import::SOURCE_EXTENSIONS)
                        .add_filter("Scripts, scenes and diagrams", &["x", "kscene", "kdiagram"])
                        .pick_files()
                    {
                        for path in files {
                            let result = self.editor.import_asset(&path).map(|_| ());
                            self.editor.report(result);
                        }
                    }
                }
                Request::SaveTheme => {
                    if let Some(dir) = config_dir() {
                        let _ = std::fs::create_dir_all(&dir);
                        let mode = if theme::is_light() { "light" } else { "dark" };
                        let _ = std::fs::write(dir.join("theme.txt"), mode);
                    }
                }
                Request::ImportPublisherKey => {
                    if let Some(file) = rfd::FileDialog::new().set_title("Import a Kit publisher key").pick_file() {
                        let result = (|| -> Result<String> {
                            let text = std::fs::read_to_string(&file)?;
                            let key = kit_export_security::PublisherKey::from_file_text(&text)?;
                            let path = export::default_key_path().context("no settings folder")?;
                            anyhow::ensure!(
                                !path.exists(),
                                "A publisher key already exists at {}. Move it away (keep a backup) to import another.",
                                path.display()
                            );
                            key.save(&path)?;
                            Ok(key.fingerprint())
                        })();
                        match result {
                            Ok(fp) => self.editor.notify(format!("Imported publisher key {fp}")),
                            Err(e) => self.editor.report(Err(e)),
                        }
                        self.ui.export.refresh_key();
                    }
                }
                Request::PickExportFolder => {
                    let start = self.ui.export.destination(&self.editor);
                    let mut dialog = rfd::FileDialog::new().set_title("Export the game into…");
                    if let Some(dir) = start.as_ref().and_then(|d| d.ancestors().find(|a| a.is_dir())) {
                        dialog = dialog.set_directory(dir);
                    }
                    if let Some(dir) = dialog.pick_folder() {
                        self.ui.export.folder = Some(dir);
                    }
                }
            }
        }
    }

    fn frame(&mut self, event_loop: &ActiveEventLoop) -> Result<()> {
        self.sync_mcp();
        let now = Instant::now();
        let dt = (now - self.last).as_secs_f32().min(0.25);
        self.last = now;
        self.fps_acc.0 += dt;
        self.fps_acc.1 += 1;
        if self.fps_acc.0 >= 0.5 {
            self.ui.fps = self.fps_acc.1 as f32 / self.fps_acc.0;
            self.fps_acc = (0.0, 0);
        }

        self.sync_popup(event_loop)?;
        let Some(gpu) = self.gpu.as_mut() else { return Ok(()) };
        let detached = false;
        self.ui.native_popups = !self.popups.is_empty();
        let raw = gpu.egui_state.take_egui_input(&gpu.window);
        let editor = &mut self.editor;
        let ui_state = &mut self.ui;
        let mut output = self.egui_ctx.run_ui(raw, |ui| ui::draw(ui, editor, ui_state, detached));
        gpu.egui_state.handle_platform_output(&gpu.window, std::mem::take(&mut output.platform_output));
        // Take texture changes out right away; egui asserts they are all applied.
        let textures_set: Vec<_> = output.textures_delta.set.drain().collect();
        let textures_free: Vec<_> = output.textures_delta.free.drain().collect();

        // Simulation. Scripts see the viewport as their screen.
        let ppp = output.pixels_per_point;
        let vp = self.ui.viewport_rect;
        if vp.is_positive() {
            kit::engine::winit_input::set_view(
                &self.editor.app.world,
                kit::math::Vec2::new(vp.min.x * ppp, vp.min.y * ppp),
                kit::math::Vec2::new(vp.width() * ppp, vp.height() * ppp),
            );
        }
        self.editor.camera.tick(dt);
        self.editor.app.update(dt);
        // The game owns the pointer only while playing in Game View with the
        // viewport focused (Esc gives it back).
        let owns_pointer = self.editor.playing && self.editor.settings.game_camera && self.ui.viewport_focused;
        kit::engine::winit_input::apply_pointer(&gpu.window, &self.editor.app.world, owns_pointer, &mut self.pointer);
        let at_rest = !self.egui_ctx.input(|i| i.pointer.any_down()) && self.egui_ctx.memory(|m| m.focused().is_none());
        self.editor.track_changes(at_rest);

        let title = format!(
            "Kit — {} — {}{}",
            self.editor.project_title(),
            self.editor.scene_name(),
            if self.editor.scene_dirty() { " •" } else { "" }
        );
        let gpu = self.gpu.as_mut().unwrap();
        if title != self.title {
            gpu.window.set_title(&title);
            self.title = title;
        }

        // GPU resources.
        let size = self.ui.viewport_px;
        if size[0] > 0 && size[1] > 0 && gpu.viewport.ensure(&gpu.gfx, &mut gpu.egui_renderer, size)? {
            gpu.viewport_fresh = true;
        }
        self.ui.viewport_tex = gpu.viewport.tex;
        let preview_size = self.ui.preview_px;
        let preview_on = preview_size[0] > 0 && self.ui.preview_camera.is_some();
        if preview_on && gpu.preview.ensure(&gpu.gfx, &mut gpu.egui_renderer, preview_size)? {
            gpu.preview_fresh = true;
        }
        self.ui.preview_tex = gpu.preview.tex.filter(|_| preview_on);
        for (id, deltas) in &textures_set {
            for delta in deltas {
                gpu.egui_renderer.set_texture(gpu.gfx.queue, gpu.gfx.upload_pool, *id, delta)?;
            }
        }
        gpu.renderer.prepare(&gpu.gfx, &self.editor.app.world);
        let primitives = self.egui_ctx.tessellate(std::mem::take(&mut output.shapes), output.pixels_per_point);

        if let Some(frame) = gpu.presenter.begin_frame(&gpu.gfx)? {
            let cmd = frame.cmd;
            let gfx = &gpu.gfx;
            // 1. Scene into the viewport image.
            let ed = &self.editor;
            if let Some(image) = gpu.viewport.image.as_ref().filter(|_| size[0] > 0 && size[1] > 0) {
                let old_layout = if gpu.viewport_fresh {
                    vk::ImageLayout::UNDEFINED
                } else {
                    vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL
                };
                gfx.image_barrier(
                    cmd,
                    image.image,
                    vk::ImageAspectFlags::COLOR,
                    old_layout,
                    vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
                    (vk::PipelineStageFlags::FRAGMENT_SHADER, vk::AccessFlags::SHADER_READ),
                    (vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT, vk::AccessFlags::COLOR_ATTACHMENT_WRITE),
                );
                gpu.viewport_fresh = false;
                let extent = image.extent;
                let aspect = extent.width as f32 / extent.height.max(1) as f32;
                let mut view = if ed.settings.game_camera {
                    View::from_camera(&ed.app.world, aspect).unwrap_or_else(|| ed.camera.view(aspect))
                } else {
                    let mut v = ed.camera.view(aspect);
                    if !ed.settings.grid {
                        v.grid = None;
                    }
                    if let Some(sel) = ed.selected.filter(|_| !ed.playing) {
                        v.selected = kit::scene::descendants_and_self(&ed.app.world, sel);
                    }
                    if theme::is_light() {
                        v.backdrop = false;
                        v.clear = ed.light_background();
                    }
                    v.post = ed.settings.volumes;
                    v
                };
                rigg_mode::decorate_view(ed, &mut view);
                view.lighting = ed.settings.lighting;
                view.wireframe = ed.settings.wireframe;
                view.time = ed.app.world.resource::<kit::core::Time>().elapsed as f32;
                let target = Target { image: image.image, view: image.view, extent, format: VIEWPORT_FORMAT };
                gpu.renderer.render(gfx, cmd, frame.frame_index, &target, &view, &ed.app.world)?;
                self.ui.shadow_stats = gpu.renderer.shadow_stats().filter(|stats| stats.volume_lights > 0);
                gfx.image_barrier(
                    cmd,
                    image.image,
                    vk::ImageAspectFlags::COLOR,
                    vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
                    vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
                    (vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT, vk::AccessFlags::COLOR_ATTACHMENT_WRITE),
                    (vk::PipelineStageFlags::FRAGMENT_SHADER, vk::AccessFlags::SHADER_READ),
                );
            }
            // 1b. Camera preview (picture-in-picture).
            if let (true, Some(cam), Some(img)) = (preview_on, self.ui.preview_camera, gpu.preview.image.as_ref()) {
                let old_layout = if gpu.preview_fresh {
                    vk::ImageLayout::UNDEFINED
                } else {
                    vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL
                };
                gfx.image_barrier(
                    cmd,
                    img.image,
                    vk::ImageAspectFlags::COLOR,
                    old_layout,
                    vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
                    (vk::PipelineStageFlags::FRAGMENT_SHADER, vk::AccessFlags::SHADER_READ),
                    (vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT, vk::AccessFlags::COLOR_ATTACHMENT_WRITE),
                );
                gpu.preview_fresh = false;
                let aspect = img.extent.width as f32 / img.extent.height.max(1) as f32;
                if let Some(mut pv) = View::from_camera_entity(&ed.app.world, cam, aspect) {
                    pv.lighting = ed.settings.lighting;
                    let target =
                        Target { image: img.image, view: img.view, extent: img.extent, format: VIEWPORT_FORMAT };
                    gpu.renderer.render(gfx, cmd, frame.frame_index, &target, &pv, &ed.app.world)?;
                }
                gfx.image_barrier(
                    cmd,
                    img.image,
                    vk::ImageAspectFlags::COLOR,
                    vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
                    vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
                    (vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT, vk::AccessFlags::COLOR_ATTACHMENT_WRITE),
                    (vk::PipelineStageFlags::FRAGMENT_SHADER, vk::AccessFlags::SHADER_READ),
                );
            }

            // 2. The UI into the swapchain.
            let [r, g, b, _] = theme::BG().to_array();
            let bg = kit::render::srgb_to_linear(kit::math::Vec4::new(
                r as f32 / 255.0,
                g as f32 / 255.0,
                b as f32 / 255.0,
                1.0,
            ));
            let color = [vk::RenderingAttachmentInfo::default()
                .image_view(frame.view)
                .image_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
                .load_op(vk::AttachmentLoadOp::CLEAR)
                .store_op(vk::AttachmentStoreOp::STORE)
                .clear_value(vk::ClearValue { color: vk::ClearColorValue { float32: bg.to_array() } })];
            let rendering = vk::RenderingInfo::default()
                .render_area(vk::Rect2D { offset: vk::Offset2D::default(), extent: frame.extent })
                .layer_count(1)
                .color_attachments(&color);
            unsafe { gfx.device.cmd_begin_rendering(cmd, &rendering) };
            gpu.egui_renderer.cmd_draw(cmd, frame.extent, output.pixels_per_point, &primitives)?;
            unsafe { gfx.device.cmd_end_rendering(cmd) };

            self.auto.frame_count += 1;
            let capture = self.auto.screenshot.is_some() && self.auto.frame_count >= self.auto.frames.max(3);
            let readback = if capture { Some(record_capture(gfx, cmd, frame.image, frame.extent)?) } else { None };
            let (format, extent) = (frame.format, frame.extent);
            gpu.presenter.end_frame(gfx, frame)?;
            if let Some(mut buf) = readback {
                gfx.wait_idle();
                let mut pixels = buf.mapped().map(|m| m.to_vec()).unwrap_or_default();
                buf.destroy(gfx);
                if matches!(format, vk::Format::B8G8R8A8_SRGB | vk::Format::B8G8R8A8_UNORM) {
                    for px in pixels.chunks_exact_mut(4) {
                        px.swap(0, 2);
                    }
                }
                let path = self.auto.screenshot.take().unwrap();
                image::save_buffer(&path, &pixels, extent.width, extent.height, image::ColorType::Rgba8)?;
                log::info!("screenshot written to {}", path.display());
                event_loop.exit();
            }
        }

        if !textures_free.is_empty() {
            gpu.gfx.wait_idle();
            for id in &textures_free {
                gpu.egui_renderer.free_texture(*id)?;
            }
        }

        for index in 0..self.popups.len() {
            self.render_popup(index)?;
        }

        self.handle_requests();

        // Keep animating while something moves; otherwise sleep until egui needs us.
        let repaint =
            output.viewport_output.get(&egui::ViewportId::ROOT).map(|v| v.repaint_delay).unwrap_or(Duration::MAX);
        let gpu = self.gpu.as_ref().unwrap();
        if self.editor.playing
            || self.editor.camera.auto_rotate
            || self.editor.camera.animating()
            || repaint.is_zero()
            || self.auto.screenshot.is_some()
        {
            gpu.window.request_redraw();
            event_loop.set_control_flow(ControlFlow::Poll);
        } else if repaint < Duration::from_secs(10) {
            event_loop.set_control_flow(ControlFlow::WaitUntil(Instant::now() + repaint));
        } else {
            // Poll slowly so script/texture hot reload is noticed.
            event_loop.set_control_flow(ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(500)));
        }

        Ok(())
    }

    fn render_popup(&mut self, index: usize) -> Result<()> {
        let Some(popup) = self.popups.get_mut(index) else { return Ok(()) };
        let Some(gpu) = self.gpu.as_mut() else { return Ok(()) };
        let raw = popup.egui_state.take_egui_input(&popup.window);
        let kind = popup.kind;
        let mut output = popup.egui_ctx.run_ui(raw, |ui| ui::draw_popup(ui, &mut self.editor, &mut self.ui, kind));
        popup.egui_state.handle_platform_output(&popup.window, std::mem::take(&mut output.platform_output));
        let textures_set: Vec<_> = output.textures_delta.set.drain().collect();
        let textures_free: Vec<_> = output.textures_delta.free.drain().collect();
        for (id, deltas) in &textures_set {
            for delta in deltas {
                popup.egui_renderer.set_texture(gpu.gfx.queue, gpu.gfx.upload_pool, *id, delta)?;
            }
        }
        let primitives = popup.egui_ctx.tessellate(std::mem::take(&mut output.shapes), output.pixels_per_point);
        if let Some(frame) = popup.presenter.begin_frame(&gpu.gfx)? {
            let color = [vk::RenderingAttachmentInfo::default()
                .image_view(frame.view)
                .image_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
                .load_op(vk::AttachmentLoadOp::CLEAR)
                .store_op(vk::AttachmentStoreOp::STORE)
                .clear_value(vk::ClearValue { color: vk::ClearColorValue { float32: [0.0, 0.0, 0.0, 0.0] } })];
            let rendering = vk::RenderingInfo::default()
                .render_area(vk::Rect2D { offset: vk::Offset2D::default(), extent: frame.extent })
                .layer_count(1)
                .color_attachments(&color);
            unsafe { gpu.gfx.device.cmd_begin_rendering(frame.cmd, &rendering) };
            popup.egui_renderer.cmd_draw(frame.cmd, frame.extent, output.pixels_per_point, &primitives)?;
            unsafe { gpu.gfx.device.cmd_end_rendering(frame.cmd) };
            popup.presenter.end_frame(&gpu.gfx, frame)?;
        }
        if !textures_free.is_empty() {
            gpu.gfx.wait_idle();
            for id in textures_free {
                popup.egui_renderer.free_texture(id)?;
            }
        }
        if !ui::popup_kinds(&self.ui, &self.editor).contains(&kind) {
            gpu.window.request_redraw();
        }
        Ok(())
    }

    fn shutdown(&mut self) {
        self.mcp.take();
        self.editor.stop();
        if !self.popups.is_empty() {
            if let Some(gpu) = &self.gpu {
                gpu.gfx.wait_idle();
            }
            for mut popup in self.popups.drain(..) {
                drop(popup.egui_renderer);
                if let Some(gpu) = &self.gpu {
                    popup.presenter.destroy(&gpu.gfx);
                }
            }
        }
        if let Some(mut gpu) = self.gpu.take() {
            gpu.gfx.wait_idle();
            gpu.renderer.destroy(&gpu.gfx);
            gpu.viewport.destroy(&gpu.gfx);
            gpu.preview.destroy(&gpu.gfx);
            drop(gpu.egui_renderer);
            gpu.presenter.destroy(&gpu.gfx);
            drop(gpu.gfx);
        }
    }
}

impl ApplicationHandler for EditorApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.gpu.is_none() {
            if let Err(e) = self.init(event_loop) {
                self.error = Some(e);
                event_loop.exit();
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        let Some(gpu) = self.gpu.as_mut() else { return };
        let popup_index = self.popups.iter().position(|popup| popup.window.id() == id);
        if let Some(popup_index) = popup_index {
            let popup = &mut self.popups[popup_index];
            let response = popup.egui_state.on_window_event(&popup.window, &event);
            if response.repaint {
                popup.window.request_redraw();
            }
            match event {
                WindowEvent::CursorMoved { position, .. } => {
                    popup.cursor_pos = [position.x, position.y];
                }
                WindowEvent::MouseInput { state: ElementState::Pressed, button: MouseButton::Left, .. }
                    if popup.cursor_pos[1] <= 34.0 * popup.window.scale_factor()
                        && popup.cursor_pos[0]
                            < (f64::from(popup.window.inner_size().width) - 48.0 * popup.window.scale_factor())
                                .max(0.0) =>
                {
                    let _ = popup.window.drag_window();
                }
                WindowEvent::CloseRequested => {
                    ui::close_popup(popup.kind, &mut self.ui, &mut self.editor);
                    popup.window.request_redraw();
                }
                WindowEvent::Resized(size) => {
                    popup.presenter.resize(size.width, size.height);
                    popup.window.request_redraw();
                }
                WindowEvent::RedrawRequested => {
                    if let Err(e) = self.render_popup(popup_index) {
                        self.error = Some(e);
                        self.shutdown();
                        event_loop.exit();
                    }
                }
                _ => {}
            }
            return;
        }
        if id != gpu.window.id() {
            return;
        }
        // The running game gets input only while the viewport has focus.
        if self.editor.playing && self.ui.viewport_focused {
            kit::engine::winit_input::handle_event(&self.editor.app.world, &event);
        }
        let response = gpu.egui_state.on_window_event(&gpu.window, &event);
        if response.repaint {
            gpu.window.request_redraw();
        }
        match event {
            WindowEvent::CloseRequested => {
                if self.ui.has_unsaved_interface() {
                    if let Some(interface) = self.ui.interface.as_mut() {
                        if let Err(error) = interface.save(&mut self.editor) {
                            self.editor.report(Err(error));
                            self.editor.notify("Fix or revert the interface draft before closing.");
                            gpu.window.request_redraw();
                            return;
                        }
                    }
                }
                if self.editor.scene_dirty() {
                    let r = self.editor.save_scene();
                    self.editor.report(r);
                }
                for i in 0..self.editor.scripts.len() {
                    if self.editor.scripts[i].dirty() {
                        self.editor.save_script(i);
                    }
                }
                self.shutdown();
                event_loop.exit();
            }
            WindowEvent::Resized(size) => {
                gpu.presenter.resize(size.width, size.height);
                gpu.window.request_redraw();
            }
            WindowEvent::RedrawRequested => {
                if let Err(e) = self.frame(event_loop) {
                    self.error = Some(e);
                    self.shutdown();
                    event_loop.exit();
                }
            }
            _ => {}
        }
    }

    fn device_event(
        &mut self,
        _event_loop: &ActiveEventLoop,
        _id: winit::event::DeviceId,
        event: winit::event::DeviceEvent,
    ) {
        if self.editor.playing && self.ui.viewport_focused {
            kit::engine::winit_input::handle_device_event(&self.editor.app.world, &event);
        }
    }

    fn about_to_wait(&mut self, _event_loop: &ActiveEventLoop) {
        if let Some(gpu) = &self.gpu {
            if self.editor.playing || self.editor.camera.auto_rotate || self.editor.camera.animating() {
                gpu.window.request_redraw();
            }
        }
    }

    fn new_events(&mut self, _event_loop: &ActiveEventLoop, cause: winit::event::StartCause) {
        if matches!(cause, winit::event::StartCause::ResumeTimeReached { .. }) {
            if let Some(gpu) = &self.gpu {
                gpu.window.request_redraw();
            }
        }
    }

    fn exiting(&mut self, _event_loop: &ActiveEventLoop) {
        self.shutdown();
    }
}

fn main() {
    let args: Vec<_> = std::env::args_os().collect();
    if args.get(1).is_some_and(|arg| arg == "--native-circuit-host") {
        let code = native_circuit::host(&args[2..]);
        std::process::exit(code);
    }
    env_logger::Builder::from_env(
        env_logger::Env::default().default_filter_or("info,naga=warn,egui_ash_renderer=warn"),
    )
    .init();
    let mut project = None;
    let mut auto = Automation::default();
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "-h" | "--help" => {
                println!("kit-editor {}\nusage: kit-editor [project-folder]", kit::VERSION);
                return;
            }
            "-V" | "--version" => {
                println!("kit-editor {}", kit::VERSION);
                return;
            }
            "--screenshot" => auto.screenshot = args.next().map(PathBuf::from),
            "--frames" => auto.frames = args.next().and_then(|f| f.parse().ok()).unwrap_or(0),
            "--select" => auto.select = args.next(),
            "--script" => auto.script = args.next(),
            "--play" => auto.play = true,
            "--canvas" => auto.canvas = true,
            "--diagram" => auto.diagram = true,
            "--rex" => auto.rex = true,
            "--rig" => auto.rig = args.next(),
            "--rename" => auto.rename = args.next(),
            "--rex-ask" => auto.rex_ask = args.next(),
            "--rex-mode" => auto.rex_mode = args.next(),
            "--settings" => auto.settings = true,
            "--wizard" => auto.wizard = true,
            "--new-script" => auto.new_script = true,
            "--terrain" => auto.terrain = true,
            "--light" => auto.light = Some(true),
            "--dark" => auto.light = Some(false),
            "--export" => auto.export = args.next().map(PathBuf::from),
            "--platform" => auto.platform = args.next(),
            "--protect" => auto.protect = args.next(),
            "--key" => auto.key = args.next().map(PathBuf::from),
            "--new-key" => auto.new_key = args.next().map(PathBuf::from),
            other => project = Some(PathBuf::from(other)),
        }
    }
    if let Some(path) = auto.new_key.clone() {
        // Creates a publisher signing key; prints only its public fingerprint.
        let result = kit_export_security::PublisherKey::generate().and_then(|k| k.save(&path).map(|()| k));
        match result {
            Ok(k) => println!("Created publisher key {} ({})", path.display(), k.fingerprint()),
            Err(e) => {
                eprintln!("kit-editor: {e:#}");
                std::process::exit(1);
            }
        }
        return;
    }
    if let Some(dest) = auto.export.clone() {
        let result =
            export_headless(project, &dest, auto.platform.as_deref(), auto.protect.as_deref(), auto.key.clone());
        match result {
            Ok(out) => println!("Exported to {}", out.display()),
            Err(e) => {
                eprintln!("kit-editor: {e:#}");
                std::process::exit(1);
            }
        }
        return;
    }
    if let Err(e) = run(project, auto) {
        eprintln!("kit-editor: {e:#}");
        log::error!("{e:#}");
        std::process::exit(1);
    }
}

/// `kit-editor <project> --export <folder> [--platform linux|windows|macos]`: export without a window.
fn export_headless(
    project: Option<PathBuf>,
    dest: &Path,
    platform: Option<&str>,
    protect: Option<&str>,
    key: Option<PathBuf>,
) -> Result<PathBuf> {
    let project = project.context("pass the project folder to export")?;
    let id = platform.unwrap_or(export::host());
    let platform = export::platform(id).with_context(|| format!("unknown platform `{id}`"))?;
    let protection = match protect {
        None => export::Protection::Standard,
        Some(p) => export::Protection::parse(p)
            .with_context(|| format!("unknown protection `{p}` (use standard, signed or encrypted)"))?,
    };
    if let Err(why) = export::protection_supported(&platform, protection) {
        anyhow::bail!("{why}");
    }
    let mut editor = Editor::new();
    editor.open_project(&project)?;
    let mut job = editor.export_job(&platform, dest)?;
    job.protection = protection;
    job.key_file = key;
    if job.needs_build() {
        eprintln!("The {} player doesn't match this editor; rebuilding it first…", platform.name);
    }
    job.run()
}

fn run(project: Option<PathBuf>, auto: Automation) -> Result<()> {
    let egui_ctx = egui::Context::default();
    theme::apply(&egui_ctx);
    let saved = config_dir().and_then(|d| std::fs::read_to_string(d.join("theme.txt")).ok());
    let light = auto.light.unwrap_or(saved.as_deref().map(str::trim) == Some("light"));
    theme::set_light(&egui_ctx, light);
    let mut editor = Editor::new();
    editor.controls = controls::Controls::load();
    let mut app = EditorApp {
        auto,
        editor,
        ui: UiState::new(load_recent(), String::new()),
        egui_ctx,
        gpu: None,
        popups: Vec::new(),
        last: Instant::now(),
        fps_acc: (0.0, 0),
        startup_project: project,
        error: None,
        title: String::new(),
        pointer: Default::default(),
        mcp: None,
    };
    let mut builder = EventLoop::builder();
    #[cfg(target_os = "linux")]
    {
        use winit::platform::x11::EventLoopBuilderExtX11 as _;
        // Winit's X11 backend delivers file drops. Its Wayland backend uses the file picker.
        if x11rb::connect(None).is_ok() {
            builder.with_x11();
        }
    }
    let event_loop = builder.build().context("creating event loop")?;
    event_loop.run_app(&mut app)?;
    match app.error {
        Some(e) => Err(e),
        None => Ok(()),
    }
}
