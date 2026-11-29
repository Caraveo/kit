//! Native shader graph editor, owned by the Shaders Circuit.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::{Path, PathBuf};

use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect, Sense, Stroke, Vec2, pos2, vec2};
use kit_shaders_compiler::{GRAPH_VERSION, Graph, Node, NodeId, Operation};

#[allow(dead_code)]
#[path = "../../../../editor/src/theme.rs"]
mod kit_theme;
mod preview;
mod rex;

const WIDTH: f32 = 200.0;
const HEIGHT: f32 = 96.0;
const DEFAULT_CODE: &str =
    "@fragment\nfn fs_main() -> @location(0) vec4<f32> {\n    return vec4<f32>(0.2, 0.6, 0.3, 1.0);\n}\n";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Graph,
    Code,
}

pub struct Editor {
    graph: Graph,
    saved: Graph,
    path: Option<PathBuf>,
    project: Option<PathBuf>,
    mode: Mode,
    code: String,
    saved_code: String,
    code_path: Option<PathBuf>,
    code_editor_generation: u64,
    selected: Option<NodeId>,
    wire: Option<NodeId>,
    scene_rect: Option<Rect>,
    search: String,
    undo: Vec<Graph>,
    redo: Vec<Graph>,
    drag_before: Option<Graph>,
    diagnostics: String,
    source: String,
    compiled: Option<Vec<u32>>,
    pending: Option<(Pending, Mode)>,
    close_requested: bool,
    allow_close: bool,
    rex: rex::Rex,
    preview: preview::Preview,
    preview_graph: Option<Graph>,
    preview_mode: Option<Mode>,
    #[cfg(test)]
    pins: BTreeMap<(NodeId, i32), Pos2>,
    #[cfg(test)]
    compile_button: Option<Rect>,
}

#[derive(Clone, Copy)]
enum Pending {
    New,
    Open,
    Close,
}

impl Default for Editor {
    fn default() -> Self {
        let graph = Graph {
            version: GRAPH_VERSION,
            nodes: vec![Node { id: 1, operation: Operation::Color { value: [0.2, 0.6, 0.3, 1.0] }, pos: [80.0, 80.0] }],
            output: 1,
        };
        Self {
            saved: graph.clone(),
            graph,
            path: None,
            project: None,
            mode: Mode::Graph,
            code: DEFAULT_CODE.into(),
            saved_code: DEFAULT_CODE.into(),
            code_path: None,
            code_editor_generation: 0,
            selected: None,
            wire: None,
            scene_rect: None,
            search: String::new(),
            undo: Vec::new(),
            redo: Vec::new(),
            drag_before: None,
            diagnostics: String::new(),
            source: String::new(),
            compiled: None,
            pending: None,
            close_requested: false,
            allow_close: false,
            rex: rex::Rex::default(),
            preview: preview::Preview::default(),
            preview_graph: None,
            preview_mode: None,
            #[cfg(test)]
            pins: BTreeMap::new(),
            #[cfg(test)]
            compile_button: None,
        }
    }
}

fn inputs(op: &Operation) -> [Option<NodeId>; 2] {
    match op {
        Operation::Add { left, right } | Operation::Multiply { left, right } => [*left, *right],
        _ => [None, None],
    }
}

fn set_input(op: &mut Operation, slot: usize, value: Option<NodeId>) -> bool {
    match op {
        Operation::Add { left, right } | Operation::Multiply { left, right } => {
            if slot == 0 {
                *left = value
            } else {
                *right = value
            };
            true
        }
        _ => false,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Type {
    Float,
    Color,
}

/// Check a connection without requiring unrelated, unfinished nodes to compile.
fn connect(graph: &mut Graph, from: NodeId, to: NodeId, slot: usize) -> Result<(), &'static str> {
    if slot > 1 || !graph.nodes.iter().any(|n| n.id == from) {
        return Err("Invalid connection");
    }
    let mut next = graph.clone();
    let target = next.nodes.iter_mut().find(|n| n.id == to).ok_or("Invalid connection")?;
    if !set_input(&mut target.operation, slot, Some(from)) {
        return Err("This node has no input");
    }
    let map: BTreeMap<_, _> = next.nodes.iter().map(|n| (n.id, n)).collect();
    let mut remaining: BTreeSet<_> = map.keys().copied().collect();
    let mut types = BTreeMap::new();
    loop {
        let mut changed = false;
        for id in remaining.clone() {
            let node = map[&id];
            let deps: Vec<_> = inputs(&node.operation).into_iter().flatten().collect();
            if deps.iter().any(|dep| !map.contains_key(dep)) {
                return Err("Connection refers to a missing node");
            }
            if deps.iter().any(|dep| remaining.contains(dep)) {
                continue;
            }
            let known: Vec<_> = deps.iter().filter_map(|dep| types.get(dep).copied()).collect();
            if known.windows(2).any(|pair| pair[0] != pair[1]) {
                return Err("Input types do not match");
            }
            let ty = match node.operation {
                Operation::Float { .. } => Some(Type::Float),
                Operation::Color { .. } => Some(Type::Color),
                _ => known.first().copied(),
            };
            if let Some(ty) = ty {
                types.insert(id, ty);
            }
            remaining.remove(&id);
            changed = true;
        }
        if remaining.is_empty() {
            break;
        }
        if !changed {
            return Err("Connection would create a cycle");
        }
    }
    *graph = next;
    Ok(())
}

impl Editor {
    pub fn with_context(creation: &eframe::CreationContext<'_>) -> Self {
        let mut editor = Self::default();
        editor.preview.configure(creation);
        editor
    }

    pub fn for_project(project: PathBuf) -> Self {
        Self { project: Some(project), ..Self::default() }
    }

    fn file_dialog(&self) -> rfd::FileDialog {
        let dialog = match self.mode {
            Mode::Graph => rfd::FileDialog::new().add_filter("Shader graph", &["shadergraph"]),
            Mode::Code => rfd::FileDialog::new().add_filter("WGSL source", &["wgsl"]),
        };
        match &self.project {
            Some(project) => dialog.set_directory(project),
            None => dialog,
        }
    }

    fn change(&mut self, f: impl FnOnce(&mut Graph)) {
        let before = self.graph.clone();
        f(&mut self.graph);
        if self.graph != before {
            self.undo.push(before);
            self.redo.clear();
        }
    }

    fn add(&mut self, operation: Operation) {
        let Some(id) = self.graph.nodes.iter().map(|n| n.id).max().unwrap_or(0).checked_add(1) else {
            self.diagnostics = "No node IDs available".into();
            return;
        };
        let p = self.scene_rect.map_or(pos2(80.0, 80.0), |r| r.center());
        self.change(|graph| graph.nodes.push(Node { id, operation, pos: [p.x, p.y] }));
        self.selected = Some(id);
    }

    fn delete_selected(&mut self) {
        let Some(id) = self.selected else { return };
        if self.graph.nodes.len() == 1 || self.graph.output == id {
            self.diagnostics = "Choose another output before deleting this node".into();
            return;
        }
        self.change(|g| {
            g.nodes.retain(|n| n.id != id);
            for n in &mut g.nodes {
                for slot in 0..2 {
                    if inputs(&n.operation)[slot] == Some(id) {
                        set_input(&mut n.operation, slot, None);
                    }
                }
            }
        });
        self.selected = None;
        self.wire = None;
    }

    fn save(&mut self) -> bool {
        let path = match self.mode {
            Mode::Graph => self.path.clone(),
            Mode::Code => self.code_path.clone(),
        }
        .or_else(|| self.file_dialog().save_file());
        let Some(path) = path else { return false };
        let result = match self.mode {
            Mode::Graph => self.save_to(&path),
            Mode::Code => self.save_code_to(&path),
        };
        match result {
            Ok(()) => {
                self.diagnostics = "Saved".into();
                true
            }
            Err(error) => {
                self.diagnostics = format!("Save failed: {error}");
                false
            }
        }
    }

    fn save_to(&mut self, path: &Path) -> Result<(), Box<dyn std::error::Error>> {
        let text = serde_json::to_string_pretty(&self.graph)? + "\n";
        write_atomic(path, text.as_bytes())?;
        self.saved = self.graph.clone();
        self.path = Some(path.to_owned());
        Ok(())
    }

    fn save_code_to(&mut self, path: &Path) -> Result<(), Box<dyn std::error::Error>> {
        write_atomic(path, self.code.as_bytes())?;
        self.saved_code = self.code.clone();
        self.code_path = Some(path.to_owned());
        Ok(())
    }

    fn export_spirv(&self, path: &Path) -> Result<(), Box<dyn std::error::Error>> {
        let output = path.canonicalize().ok();
        for document in [self.path.as_ref(), self.code_path.as_ref()].into_iter().flatten() {
            if document == path
                || output.as_ref().zip(document.canonicalize().ok().as_ref()).is_some_and(|(a, b)| a == b)
            {
                return Err("Cannot overwrite an open shader document".into());
            }
        }
        let compiled = self.compiled.as_ref().ok_or("Compile a shader before exporting")?;
        let bytes: Vec<u8> = compiled.iter().flat_map(|w| w.to_le_bytes()).collect();
        write_atomic(path, &bytes)
    }

    fn open_code_path(&mut self, path: &Path) -> Result<(), String> {
        let code = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
        self.saved_code = code.clone();
        self.code = code;
        self.code_path = Some(path.to_owned());
        self.code_editor_generation = self.code_editor_generation.wrapping_add(1);
        self.diagnostics.clear();
        Ok(())
    }

    fn dirty(&self) -> bool {
        match self.mode {
            Mode::Graph => self.graph != self.saved,
            Mode::Code => self.code != self.saved_code,
        }
    }

    fn any_dirty(&self) -> bool {
        self.graph != self.saved || self.code != self.saved_code
    }

    fn save_dirty_documents(&mut self) -> bool {
        let mode = self.mode;
        let graph_saved = if self.graph != self.saved {
            self.mode = Mode::Graph;
            self.save()
        } else {
            true
        };
        let code_saved = if graph_saved && self.code != self.saved_code {
            self.mode = Mode::Code;
            self.save()
        } else {
            graph_saved
        };
        self.mode = mode;
        graph_saved && code_saved
    }

    fn compile_current(&mut self) {
        let result = match self.mode {
            Mode::Graph => kit_shaders_compiler::compile(&self.graph).map(|shader| (shader.source, shader.spirv)),
            Mode::Code => kit_shaders_compiler::compile_source(&self.code).map(|spirv| (self.code.clone(), spirv)),
        };
        match result {
            Ok((source, spirv)) => {
                self.diagnostics = format!("Compiled {} bytes of SPIR-V", spirv.len() * 4);
                self.preview.set_source(&source);
                self.source = source;
                self.compiled = Some(spirv);
            }
            Err(error) => self.diagnostics = format!("{error:#}"),
        }
    }

    fn update_graph_preview(&mut self) {
        let mut graph = self.graph.clone();
        for node in &mut graph.nodes {
            node.pos = [0.0; 2];
        }
        if self.preview_graph.as_ref() == Some(&graph) {
            return;
        }
        self.preview_graph = Some(graph.clone());
        match kit_shaders_compiler::compile(&graph) {
            Ok(shader) => self.preview.set_source(&shader.source),
            Err(error) => self.preview.set_error(format!("Preview unavailable: {error:#}")),
        }
    }

    fn graph_to_code(&mut self) {
        if self.code != self.saved_code {
            self.diagnostics = "Save or discard the current source before replacing it".into();
            return;
        }
        match kit_shaders_compiler::compile(&self.graph) {
            Ok(shader) => {
                self.code = shader.source;
                self.code_editor_generation = self.code_editor_generation.wrapping_add(1);
                self.mode = Mode::Code;
                self.diagnostics = "Graph copied to WGSL source".into();
            }
            Err(error) => self.diagnostics = format!("{error:#}"),
        }
    }

    fn reset_graph(&mut self) {
        let new = Self::default();
        self.graph = new.graph;
        self.saved = new.saved;
        self.path = None;
        self.selected = None;
        self.wire = None;
        self.scene_rect = None;
        self.undo.clear();
        self.redo.clear();
        self.diagnostics.clear();
    }

    fn reset_code(&mut self) {
        self.code = DEFAULT_CODE.into();
        self.saved_code = self.code.clone();
        self.code_path = None;
        self.code_editor_generation = self.code_editor_generation.wrapping_add(1);
        self.diagnostics.clear();
    }

    fn save_current_or_all(&mut self, action: Pending) -> bool {
        match action {
            Pending::Close => self.save_dirty_documents(),
            _ => self.save(),
        }
    }

    fn open_path(&mut self, path: &Path) -> Result<(), String> {
        let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
        let graph: Graph = serde_json::from_str(&text).map_err(|e| e.to_string())?;
        if graph.version != GRAPH_VERSION {
            return Err("Unsupported shader graph version".into());
        }
        self.graph = graph.clone();
        self.saved = graph;
        self.path = Some(path.to_owned());
        self.selected = None;
        self.wire = None;
        self.scene_rect = None;
        self.undo.clear();
        self.redo.clear();
        self.source.clear();
        self.compiled = None;
        self.diagnostics.clear();
        Ok(())
    }

    fn perform(&mut self, action: Pending) {
        match action {
            Pending::New => match self.mode {
                Mode::Graph => self.reset_graph(),
                Mode::Code => self.reset_code(),
            },
            Pending::Open => {
                let Some(path) = self.file_dialog().pick_file() else {
                    return;
                };
                let result = match self.mode {
                    Mode::Graph => self.open_path(&path),
                    Mode::Code => self.open_code_path(&path),
                };
                if let Err(error) = result {
                    self.diagnostics = format!("Open failed: {error}");
                }
            }
            Pending::Close => self.close_requested = true,
        }
    }

    fn request(&mut self, action: Pending) {
        if if matches!(action, Pending::Close) { self.any_dirty() } else { self.dirty() } {
            self.pending = Some((action, self.mode));
        } else {
            self.perform(action);
        }
    }

    /// Render this Circuit's editor within an egui host.
    pub fn show(&mut self, root: &mut egui::Ui) {
        let ctx = root.ctx().clone();
        if self.mode == Mode::Graph && !ctx.egui_wants_keyboard_input() {
            let (undo, redo, delete, cancel) = ctx.input_mut(|input| {
                (
                    input.consume_key(egui::Modifiers::COMMAND, egui::Key::Z),
                    input.consume_key(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, egui::Key::Z),
                    input.consume_key(egui::Modifiers::NONE, egui::Key::Delete),
                    input.consume_key(egui::Modifiers::NONE, egui::Key::Escape),
                )
            });
            if redo {
                if let Some(graph) = self.redo.pop() {
                    self.undo.push(std::mem::replace(&mut self.graph, graph));
                }
            } else if undo {
                if let Some(graph) = self.undo.pop() {
                    self.redo.push(std::mem::replace(&mut self.graph, graph));
                }
            }
            if delete {
                self.delete_selected();
            }
            if cancel {
                self.wire = None;
            }
        }
        egui::Panel::top("shader_toolbar").show(root, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.strong("SHADERS");
                ui.separator();
                ui.selectable_value(&mut self.mode, Mode::Graph, "Graph");
                ui.selectable_value(&mut self.mode, Mode::Code, "Code");
                ui.separator();
                if ui.button("New").clicked() {
                    self.request(Pending::New);
                }
                if ui.button("Open").clicked() {
                    self.request(Pending::Open);
                }
                if ui.button("Save").clicked() {
                    self.save();
                }
                if self.mode == Mode::Graph && ui.button("Frame all").clicked() {
                    let mut bounds = Rect::NOTHING;
                    for node in &self.graph.nodes {
                        bounds = bounds.union(Rect::from_min_size(pos2(node.pos[0], node.pos[1]), vec2(WIDTH, HEIGHT)));
                    }
                    self.scene_rect = bounds.is_positive().then(|| bounds.expand(60.0));
                }
                if self.mode == Mode::Graph
                    && ui.add_enabled(!self.undo.is_empty(), egui::Button::new("Undo")).clicked()
                {
                    self.redo.push(std::mem::replace(&mut self.graph, self.undo.pop().unwrap()));
                }
                if self.mode == Mode::Graph
                    && ui.add_enabled(!self.redo.is_empty(), egui::Button::new("Redo")).clicked()
                {
                    self.undo.push(std::mem::replace(&mut self.graph, self.redo.pop().unwrap()));
                }
                let compile_button = ui.button("Compile");
                #[cfg(test)]
                {
                    self.compile_button = Some(compile_button.rect);
                }
                if compile_button.clicked() {
                    self.compile_current();
                }
                if self.mode == Mode::Graph
                    && ui
                        .add_enabled(self.code == self.saved_code, egui::Button::new("Graph to Code"))
                        .on_disabled_hover_text("Save the current source before replacing it")
                        .clicked()
                {
                    self.graph_to_code();
                }
                if ui.add_enabled(self.compiled.is_some(), egui::Button::new("Export last compiled SPIR-V")).clicked() {
                    if let Some(path) = rfd::FileDialog::new().add_filter("SPIR-V", &["spv"]).save_file() {
                        self.diagnostics = match self.export_spirv(&path) {
                            Ok(()) => format!("Exported {}", path.display()),
                            Err(error) => format!("Export failed: {error}"),
                        };
                    }
                }
                let path = match self.mode {
                    Mode::Graph => self.path.as_deref(),
                    Mode::Code => self.code_path.as_deref(),
                };
                let name = path.and_then(Path::file_name).and_then(|n| n.to_str()).unwrap_or("Untitled");
                ui.label(format!("{name}{}", if self.dirty() { " *" } else { "" }));
            });
        });
        if self.preview_mode != Some(self.mode) {
            self.preview_mode = Some(self.mode);
            self.preview_graph = None;
            if self.mode == Mode::Code {
                self.preview.set_error("Compile WGSL to preview it.".into());
            }
        }
        if self.mode == Mode::Graph {
            egui::Panel::left("shader_library").default_size(180.0).show(root, |ui| {
                ui.heading("Nodes");
                ui.add(egui::TextEdit::singleline(&mut self.search).hint_text("Search nodes"));
                let query = self.search.trim().to_ascii_lowercase();
                if "color".contains(&query) && ui.button("Color").clicked() {
                    self.add(Operation::Color { value: [1.0; 4] });
                }
                if "float".contains(&query) && ui.button("Float").clicked() {
                    self.add(Operation::Float { value: 1.0 });
                }
                if "add".contains(&query) && ui.button("Add").clicked() {
                    self.add(Operation::Add { left: None, right: None });
                }
                if "multiply".contains(&query) && ui.button("Multiply").clicked() {
                    self.add(Operation::Multiply { left: None, right: None });
                }
                ui.separator();
                ui.label("Drag an output pin to an input pin, or click both pins.");
                ui.label("Right-click an input pin to disconnect it.");
                ui.label("Drag a title to move a node. Scroll to zoom; middle-drag to pan.");
            });
            self.update_graph_preview();
            egui::Panel::right("shader_inspector").default_size(220.0).show(root, |ui| {
                self.inspector(ui);
                ui.separator();
                self.preview.show(ui);
            });
        } else {
            egui::Panel::right("shader_rex").default_size(280.0).resizable(true).show(root, |ui| {
                self.preview.show(ui);
                ui.separator();
                if let Some(code) = self.rex.show(ui, self.code != self.saved_code) {
                    self.code = code;
                    self.code_editor_generation = self.code_editor_generation.wrapping_add(1);
                    self.diagnostics = "Validated Rex shader copied to the source editor".into();
                }
            });
        }
        egui::Panel::bottom("shader_diagnostics").default_size(120.0).resizable(true).show(root, |ui| {
            ui.strong("Diagnostics");
            ui.label(&self.diagnostics);
            if !self.source.is_empty() {
                egui::CollapsingHeader::new("Last compiled WGSL").show(ui, |ui| {
                    egui::ScrollArea::both().show(ui, |ui| {
                        ui.code(&self.source);
                    });
                });
            }
        });
        egui::CentralPanel::default().show(root, |ui| match self.mode {
            Mode::Graph => self.canvas(ui),
            Mode::Code => {
                ui.label("WGSL source");
                egui::ScrollArea::both().auto_shrink([false, false]).show(ui, |ui| {
                    ui.add(
                        egui::TextEdit::multiline(&mut self.code)
                            .id(egui::Id::new(("shader_source", self.code_editor_generation)))
                            .font(egui::TextStyle::Monospace)
                            .code_editor()
                            .desired_width(f32::INFINITY)
                            .desired_rows(30),
                    );
                });
            }
        });
        if let Some((pending, pending_mode)) = self.pending {
            egui::Window::new("Unsaved shader changes").collapsible(false).resizable(false).show(&ctx, |ui| {
                ui.label("Save changes before continuing?");
                ui.horizontal(|ui| {
                    if ui.button("Save").clicked() {
                        self.mode = pending_mode;
                        if self.save_current_or_all(pending) {
                            self.pending = None;
                            self.perform(pending);
                        }
                    }
                    if ui.button("Discard").clicked() {
                        self.pending = None;
                        self.mode = pending_mode;
                        self.perform(pending);
                    }
                    if ui.button("Cancel").clicked() {
                        self.pending = None;
                    }
                });
            });
        }
    }

    fn inspector(&mut self, ui: &mut egui::Ui) {
        ui.heading("Inspector");
        let Some(id) = self.selected else {
            ui.label("Select a node");
            return;
        };
        let Some(node) = self.graph.nodes.iter().find(|n| n.id == id) else {
            self.selected = None;
            return;
        };
        ui.label(format!("Node {id}"));
        let mut operation = node.operation.clone();
        match &mut operation {
            Operation::Float { value } => {
                ui.add(egui::DragValue::new(value).speed(0.01));
            }
            Operation::Color { value } => {
                ui.color_edit_button_rgba_unmultiplied(value);
            }
            _ => {
                ui.label("Connect both inputs on the canvas.");
            }
        }
        if operation != node.operation {
            self.change(|g| g.nodes.iter_mut().find(|n| n.id == id).unwrap().operation = operation);
        }
        if ui.selectable_label(self.graph.output == id, "Shader output").clicked() {
            self.change(|g| g.output = id);
        }
        if ui.button("Delete node").clicked() {
            self.delete_selected();
        }
    }

    fn canvas(&mut self, ui: &mut egui::Ui) {
        let available = ui.available_rect_before_wrap();
        ui.painter().rect_filled(available, 8.0, kit_theme::STAGE_BG());
        let mut rect = self.scene_rect.unwrap_or_else(|| Rect::from_min_size(Pos2::ZERO, available.size()));
        let mut start = None;
        let mut drop_at = None;
        let mut clicked_input = None;
        let mut disconnect = None;
        let mut moved = None;
        let mut selected = None;
        let mut drag_start = false;
        let mut drag_end = false;
        egui::Scene::new()
            .zoom_range(egui::Rangef::new(0.2, 1.6))
            .drag_pan_buttons(egui::DragPanButtons::MIDDLE | egui::DragPanButtons::SECONDARY)
            .show(ui, &mut rect, |ui| {
                let painter = ui.painter();
                for node in &self.graph.nodes {
                    for (slot, input) in inputs(&node.operation).into_iter().enumerate() {
                        if let Some(source) = input.and_then(|id| self.graph.nodes.iter().find(|n| n.id == id)) {
                            let a = output_pos(source);
                            let b = input_pos(node, slot);
                            let offset = ((b.x - a.x).abs() * 0.5).max(40.0);
                            painter.add(egui::Shape::CubicBezier(egui::epaint::CubicBezierShape::from_points_stroke(
                                [a, a + vec2(offset, 0.0), b - vec2(offset, 0.0), b],
                                false,
                                Color32::TRANSPARENT,
                                Stroke::new(2.0, kit_theme::ACCENT()),
                            )));
                        }
                    }
                }
                if let Some((source, pointer)) = self
                    .wire
                    .and_then(|id| self.graph.nodes.iter().find(|node| node.id == id))
                    .zip(ui.ctx().pointer_latest_pos())
                {
                    let a = output_pos(source);
                    let b = ui.ctx().layer_transform_from_global(ui.layer_id()).unwrap_or_default() * pointer;
                    let offset = ((b.x - a.x).abs() * 0.5).max(40.0);
                    painter.add(egui::Shape::CubicBezier(egui::epaint::CubicBezierShape::from_points_stroke(
                        [a, a + vec2(offset, 0.0), b - vec2(offset, 0.0), b],
                        false,
                        Color32::TRANSPARENT,
                        Stroke::new(2.0, kit_theme::ACCENT()),
                    )));
                }
                for node in &self.graph.nodes {
                    let origin = pos2(node.pos[0], node.pos[1]);
                    let bounds = Rect::from_min_size(origin, vec2(WIDTH, HEIGHT));
                    painter.rect_filled(bounds, 7.0, kit_theme::CARD());
                    painter.rect_stroke(
                        bounds,
                        6.0,
                        Stroke::new(
                            1.0,
                            if self.selected == Some(node.id) { kit_theme::ACCENT() } else { kit_theme::CARD_BORDER() },
                        ),
                        egui::StrokeKind::Outside,
                    );
                    let title = match node.operation {
                        Operation::Float { .. } => "Float",
                        Operation::Color { .. } => "Color",
                        Operation::Add { .. } => "Add",
                        Operation::Multiply { .. } => "Multiply",
                    };
                    let header = Rect::from_min_size(origin, vec2(WIDTH, 26.0));
                    painter.rect_filled(header, 5.0, kit_theme::FIELD_BG());
                    painter.text(
                        header.left_center() + vec2(8.0, 0.0),
                        Align2::LEFT_CENTER,
                        format!("{title} #{}", node.id),
                        FontId::proportional(14.0),
                        kit_theme::TEXT_STRONG(),
                    );
                    let response = ui.interact(header, ui.id().with(("node", node.id)), Sense::click_and_drag());
                    if response.clicked() || response.drag_started() {
                        selected = Some(node.id);
                    }
                    if response.drag_started() {
                        drag_start = true;
                    }
                    if response.dragged() {
                        moved = Some((node.id, response.drag_delta()));
                    }
                    if response.drag_stopped() {
                        drag_end = true;
                    }
                    let out = output_pos(node);
                    #[cfg(test)]
                    if let Some(transform) = ui.ctx().layer_transform_to_global(ui.layer_id()) {
                        self.pins.insert((node.id, -1), transform * out);
                    }
                    painter.circle_filled(out, 6.0, kit_theme::ACCENT());
                    let output = ui.interact(
                        Rect::from_center_size(out, Vec2::splat(18.0)),
                        ui.id().with(("out", node.id)),
                        Sense::click_and_drag(),
                    );
                    if output.clicked() || output.drag_started() {
                        start = Some(node.id);
                    }
                    if output.drag_stopped() {
                        drop_at = ui
                            .ctx()
                            .pointer_latest_pos()
                            .map(|p| ui.ctx().layer_transform_from_global(ui.layer_id()).unwrap_or_default() * p);
                    }
                    if matches!(node.operation, Operation::Add { .. } | Operation::Multiply { .. }) {
                        for slot in 0..2 {
                            let pin = input_pos(node, slot);
                            #[cfg(test)]
                            if let Some(transform) = ui.ctx().layer_transform_to_global(ui.layer_id()) {
                                self.pins.insert((node.id, slot as i32), transform * pin);
                            }
                            painter.circle_filled(pin, 6.0, kit_theme::ACCENT());
                            painter.text(
                                pin + vec2(12.0, 0.0),
                                Align2::LEFT_CENTER,
                                if slot == 0 { "A" } else { "B" },
                                FontId::proportional(12.0),
                                kit_theme::TEXT(),
                            );
                            let response = ui.interact(
                                Rect::from_center_size(pin, Vec2::splat(18.0)),
                                ui.id().with(("in", node.id, slot)),
                                Sense::click(),
                            );
                            if response.clicked() {
                                clicked_input = Some((node.id, slot));
                            }
                            if response.secondary_clicked() {
                                disconnect = Some((node.id, slot));
                            }
                        }
                    }
                }
            });
        self.scene_rect = Some(rect);
        if let Some(id) = selected {
            self.selected = Some(id);
        }
        if drag_start {
            self.drag_before = Some(self.graph.clone());
        }
        if let Some((id, delta)) = moved {
            if let Some(node) = self.graph.nodes.iter_mut().find(|n| n.id == id) {
                node.pos[0] += delta.x;
                node.pos[1] += delta.y;
            }
        }
        if drag_end {
            if let Some(before) = self.drag_before.take().filter(|before| *before != self.graph) {
                self.undo.push(before);
                self.redo.clear();
            }
        }
        if let Some(id) = start {
            self.wire = Some(id);
        }
        if let Some((id, slot)) = disconnect {
            self.change(|graph| {
                if let Some(node) = graph.nodes.iter_mut().find(|node| node.id == id) {
                    set_input(&mut node.operation, slot, None);
                }
            });
            self.wire = None;
        }
        if let Some(p) = drop_at {
            clicked_input = self
                .graph
                .nodes
                .iter()
                .filter(|n| matches!(n.operation, Operation::Add { .. } | Operation::Multiply { .. }))
                .flat_map(|node| (0..2).map(move |slot| (node.id, slot, input_pos(node, slot))))
                .filter(|(_, _, pin)| pin.distance(p) <= 14.0)
                .min_by(|a, b| a.2.distance(p).total_cmp(&b.2.distance(p)))
                .map(|(id, slot, _)| (id, slot));
            if clicked_input.is_none() {
                self.wire = None;
            }
        }
        if let (Some(from), Some((to, slot))) = (self.wire, clicked_input) {
            let before = self.graph.clone();
            match connect(&mut self.graph, from, to, slot) {
                Ok(()) if self.graph != before => {
                    self.undo.push(before);
                    self.redo.clear();
                    self.diagnostics.clear();
                }
                Ok(()) => {}
                Err(error) => self.diagnostics = error.into(),
            }
            self.wire = None;
        }
    }
}

fn output_pos(node: &Node) -> Pos2 {
    pos2(node.pos[0] + WIDTH, node.pos[1] + 48.0)
}

fn input_pos(node: &Node, slot: usize) -> Pos2 {
    pos2(node.pos[0], node.pos[1] + 48.0 + slot as f32 * 25.0)
}

impl eframe::App for Editor {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        if ui.input(|input| input.viewport().close_requested()) && self.any_dirty() && !self.allow_close {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.pending = Some((Pending::Close, self.mode));
        }
        self.show(ui);
        if self.close_requested {
            self.close_requested = false;
            self.allow_close = true;
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), Box<dyn std::error::Error>> {
    let parent = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    file.write_all(bytes)?;
    file.persist(path)?;
    Ok(())
}

pub fn apply_kit_theme(ctx: &egui::Context) {
    kit_theme::apply(ctx);
    kit_theme::set_light(ctx, std::env::var("KIT_CIRCUIT_THEME").as_deref() == Ok("light"));
}

/// Entry point for the native Circuit editor helper. The host must verify the
/// package and obtain the user's consent before loading this library.
///
/// # Safety
/// `project` must point to a valid, NUL-terminated UTF-8 string for this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kit_circuit_editor_main_v1(project: *const std::ffi::c_char) -> i32 {
    let result = std::panic::catch_unwind(|| {
        if project.is_null() {
            return Err("missing project path".to_owned());
        }
        let path = unsafe { std::ffi::CStr::from_ptr(project) }.to_str().map_err(|error| error.to_string())?;
        let path = PathBuf::from(path);
        if !path.join("kit.project").is_file() {
            return Err("not a Kit project".to_owned());
        }
        eframe::run_native(
            "Shaders",
            eframe::NativeOptions::default(),
            Box::new(move |creation| {
                apply_kit_theme(&creation.egui_ctx);
                let mut editor = Editor::for_project(path);
                editor.preview.configure(creation);
                Ok(Box::new(editor))
            }),
        )
        .map_err(|error| error.to_string())
    });
    match result {
        Ok(Ok(())) => 0,
        Ok(Err(error)) => {
            eprintln!("Shaders: {error}");
            1
        }
        Err(_) => {
            eprintln!("Shaders: editor failed");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Modifiers, PointerButton, RawInput};

    #[test]
    fn native_entry_rejects_missing_or_invalid_projects() {
        assert_eq!(unsafe { kit_circuit_editor_main_v1(std::ptr::null()) }, 1);
        let temp = tempfile::tempdir().unwrap();
        let path = std::ffi::CString::new(temp.path().to_str().unwrap()).unwrap();
        assert_eq!(unsafe { kit_circuit_editor_main_v1(path.as_ptr()) }, 1);
    }

    #[test]
    fn connections_reject_cycles_and_type_mismatches() {
        let mut graph = Graph {
            version: GRAPH_VERSION,
            output: 1,
            nodes: vec![
                Node { id: 1, operation: Operation::Color { value: [1.0; 4] }, pos: [0.0; 2] },
                Node { id: 2, operation: Operation::Float { value: 1.0 }, pos: [0.0; 2] },
                Node { id: 3, operation: Operation::Add { left: None, right: None }, pos: [0.0; 2] },
                Node { id: 4, operation: Operation::Multiply { left: None, right: None }, pos: [0.0; 2] },
            ],
        };
        connect(&mut graph, 1, 3, 0).unwrap();
        assert!(connect(&mut graph, 2, 3, 1).is_err());
        connect(&mut graph, 3, 4, 0).unwrap();
        assert!(connect(&mut graph, 4, 3, 1).is_err());
        connect(&mut graph, 1, 3, 1).unwrap();
        graph.output = 4;
        connect(&mut graph, 1, 4, 1).unwrap();
        assert!(kit_shaders_compiler::compile(&graph).is_ok());
    }

    #[test]
    fn saves_and_reopens_a_graph_without_losing_work_on_open_failure() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("material.shadergraph");
        let mut editor = Editor::default();
        editor.add(Operation::Color { value: [0.1, 0.2, 0.3, 1.0] });
        editor.graph.nodes[1].pos = [300.0, 40.0];
        editor.save_to(&path).unwrap();
        let saved = editor.graph.clone();
        let mut reopened = Editor::default();
        reopened.open_path(&path).unwrap();
        assert_eq!(reopened.graph, saved);
        assert_eq!(reopened.saved, saved);
        std::fs::write(&path, "invalid").unwrap();
        assert!(reopened.open_path(&path).is_err());
        assert_eq!(reopened.graph, saved);
    }

    #[test]
    fn code_documents_compile_save_and_preserve_both_modes() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("material.wgsl");
        let mut editor = Editor::default();
        editor.add(Operation::Float { value: 2.0 });
        let graph = editor.graph.clone();
        editor.mode = Mode::Code;
        editor.code = DEFAULT_CODE.replace("0.2", "0.8");
        assert!(editor.any_dirty());
        editor.compile_current();
        assert_eq!(editor.compiled.as_ref().unwrap()[0], 0x0723_0203);
        editor.save_code_to(&path).unwrap();
        assert!(!editor.dirty());
        assert!(editor.any_dirty(), "the graph is still unsaved");
        let saved_code = editor.code.clone();
        assert!(editor.export_spirv(&path).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), saved_code);
        let binary = temp.path().join("material.spv");
        editor.export_spirv(&binary).unwrap();
        assert_eq!(&std::fs::read(binary).unwrap()[..4], &0x0723_0203u32.to_le_bytes());
        editor.reset_code();
        editor.open_code_path(&path).unwrap();
        assert_eq!(editor.code, saved_code);
        assert_eq!(editor.graph, graph);
        editor.code = "not wgsl".into();
        let last = editor.compiled.clone();
        editor.compile_current();
        assert!(editor.diagnostics.contains("shader source"));
        assert_eq!(editor.compiled, last);
        assert!(editor.open_code_path(&temp.path().join("missing")).is_err());
        assert_eq!(editor.code, "not wgsl");
    }

    #[test]
    fn graph_to_code_never_overwrites_unsaved_source() {
        let mut editor = Editor::default();
        editor.code = "unsaved".into();
        editor.graph_to_code();
        assert_eq!(editor.code, "unsaved");
        assert!(editor.mode == Mode::Graph);
        editor.reset_code();
        editor.graph_to_code();
        assert!(editor.mode == Mode::Code);
        assert!(editor.code.contains("fn fs_main"));
        assert!(editor.dirty());
        editor.request(Pending::Close);
        assert!(matches!(editor.pending, Some((Pending::Close, Mode::Code))));
    }

    #[test]
    fn canvas_pins_connect_and_compile_through_real_ui() {
        let ctx = egui::Context::default();
        let mut editor = Editor::default();
        editor.graph.nodes.push(Node {
            id: 2,
            operation: Operation::Add { left: None, right: None },
            pos: [420.0, 100.0],
        });
        editor.graph.output = 2;
        let mut time = 0.0;
        let frame = |editor: &mut Editor, time: &mut f64, events: Vec<Event>| {
            *time += 1.0 / 60.0;
            let raw = RawInput {
                time: Some(*time),
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1200.0, 800.0))),
                events,
                focused: true,
                ..Default::default()
            };
            let mut output = ctx.run_ui(raw, |ui| editor.show(ui));
            output.textures_delta.clear();
        };
        frame(&mut editor, &mut time, vec![]);
        frame(&mut editor, &mut time, vec![]);
        let click = |editor: &mut Editor, time: &mut f64, p: Pos2| {
            frame(editor, time, vec![Event::PointerMoved(p)]);
            frame(
                editor,
                time,
                vec![Event::PointerButton {
                    pos: p,
                    button: PointerButton::Primary,
                    pressed: true,
                    modifiers: Modifiers::NONE,
                }],
            );
            frame(
                editor,
                time,
                vec![Event::PointerButton {
                    pos: p,
                    button: PointerButton::Primary,
                    pressed: false,
                    modifiers: Modifiers::NONE,
                }],
            );
            frame(editor, time, vec![]);
        };
        let out = editor.pins[&(1, -1)];
        let input = editor.pins[&(2, 0)];
        click(&mut editor, &mut time, out);
        click(&mut editor, &mut time, input);
        let out = editor.pins[&(1, -1)];
        let input = editor.pins[&(2, 1)];
        frame(&mut editor, &mut time, vec![Event::PointerMoved(out)]);
        frame(
            &mut editor,
            &mut time,
            vec![Event::PointerButton {
                pos: out,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            }],
        );
        for step in 1..=10 {
            frame(&mut editor, &mut time, vec![Event::PointerMoved(out + (input - out) * (step as f32 / 10.0))]);
        }
        frame(
            &mut editor,
            &mut time,
            vec![Event::PointerButton {
                pos: input,
                button: PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            }],
        );
        assert_eq!(inputs(&editor.graph.nodes[1].operation), [Some(1), Some(1)]);
        let button = editor.compile_button.unwrap().center();
        click(&mut editor, &mut time, button);
        assert!(editor.compiled.is_some(), "{}", editor.diagnostics);
        let input = editor.pins[&(2, 0)];
        frame(&mut editor, &mut time, vec![Event::PointerMoved(input)]);
        frame(
            &mut editor,
            &mut time,
            vec![Event::PointerButton {
                pos: input,
                button: PointerButton::Secondary,
                pressed: true,
                modifiers: Modifiers::NONE,
            }],
        );
        frame(
            &mut editor,
            &mut time,
            vec![Event::PointerButton {
                pos: input,
                button: PointerButton::Secondary,
                pressed: false,
                modifiers: Modifiers::NONE,
            }],
        );
        assert_eq!(inputs(&editor.graph.nodes[1].operation), [None, Some(1)]);
    }
}
