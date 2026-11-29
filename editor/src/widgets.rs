//! Small styled widgets used across the editor.

use crate::theme::*;
use egui::{Button, CornerRadius, Response, RichText, Stroke, Ui, Vec2};

/// Transparent button with a hover tint (Dimension's header and icon buttons).
pub fn ghost(ui: &mut Ui, text: impl Into<String>) -> Response {
    ui.add(
        Button::new(RichText::new(text.into()).color(TEXT()))
            .fill(egui::Color32::TRANSPARENT)
            .stroke(Stroke::NONE)
            .corner_radius(CornerRadius::same(radius::CONTROL)),
    )
}

/// Ghost button with a keyboard hint on the right.
#[allow(dead_code)] // kept for buttons that show their shortcut
pub fn ghost_kbd(ui: &mut Ui, text: &str, kbd: &str) -> Response {
    let mut job = egui::text::LayoutJob::default();
    job.append(
        text,
        0.0,
        egui::TextFormat { color: TEXT(), font_id: egui::FontId::new(13.0, medium()), ..Default::default() },
    );
    job.append(
        kbd,
        8.0,
        egui::TextFormat {
            color: MUTED(),
            font_id: egui::FontId::proportional(11.0),
            valign: egui::Align::Center,
            ..Default::default()
        },
    );
    ui.add(
        Button::new(job)
            .fill(egui::Color32::TRANSPARENT)
            .stroke(Stroke::NONE)
            .corner_radius(CornerRadius::same(radius::CONTROL)),
    )
}

/// The lavender primary button ("Open model" in Dimension; Play in Kit).
pub fn primary(ui: &mut Ui, text: &str, kbd: Option<&str>) -> Response {
    let mut job = egui::text::LayoutJob::default();
    job.append(
        text,
        0.0,
        egui::TextFormat { color: ACCENT_TEXT(), font_id: egui::FontId::new(13.0, medium()), ..Default::default() },
    );
    if let Some(k) = kbd {
        job.append(
            k,
            10.0,
            egui::TextFormat {
                color: ACCENT_TEXT().gamma_multiply(0.75),
                background: egui::Color32::from_rgba_unmultiplied(0x29, 0x1c, 0x43, 0x22),
                font_id: egui::FontId::proportional(11.0),
                valign: egui::Align::Center,
                ..Default::default()
            },
        );
    }
    let hovered_id = ui.next_auto_id();
    let hovered = ui.ctx().read_response(hovered_id).is_some_and(|r| r.hovered());
    ui.add(
        Button::new(job)
            .fill(if hovered { ACCENT_HOVER() } else { ACCENT() })
            .stroke(Stroke::NONE)
            .corner_radius(CornerRadius::same(radius::CONTROL))
            // Primary buttons: 36 px.
            .min_size(Vec2::new(0.0, 36.0)),
    )
}

/// A dock toggle (Wireframe / Lighting / Grid ...).
pub fn dock_toggle(ui: &mut Ui, icon: &str, label: &str, on: bool) -> Response {
    // Active: the selected surface with accent text; inactive: plain.
    let selected = if is_light() {
        egui::Color32::from_rgb(0xea, 0xe4, 0xfa)
    } else {
        egui::Color32::from_rgb(0x39, 0x30, 0x4e)
    };
    let text = RichText::new(format!("{icon}  {label}"))
        .font(egui::FontId::new(13.0, medium()))
        .color(if on { PRESSED_TEXT() } else { DOCK_TEXT() });
    let button = Button::new(text)
        .fill(if on { selected } else { egui::Color32::TRANSPARENT })
        .stroke(Stroke::NONE)
        .corner_radius(CornerRadius::same(radius::CONTROL))
        // Standard button height: 32 px.
        .min_size(Vec2::new(0.0, 32.0));
    ui.add(button)
}

/// A small bordered tag ("DEMO" / "MODEL" badges).
pub fn badge(ui: &mut Ui, text: &str) {
    egui::Frame::new()
        .stroke(Stroke::new(1.0, BADGE_BORDER()))
        .corner_radius(CornerRadius::same(4))
        .inner_margin(egui::Margin::symmetric(6, 2))
        .show(ui, |ui| {
            ui.label(RichText::new(text).font(egui::FontId::new(10.5, semibold())).color(BADGE_TEXT()));
        });
}

/// A panel heading ("OBJECTS", "INSPECTOR"): Inter SemiBold, no added
/// letter spacing.
pub fn section_label(ui: &mut Ui, text: &str) {
    let mut job = egui::text::LayoutJob::default();
    job.append(
        text,
        0.0,
        egui::TextFormat { font_id: egui::FontId::new(11.5, semibold()), color: LABEL(), ..Default::default() },
    );
    ui.label(job);
}

pub fn spaced(text: &str, size: f32, color: egui::Color32) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    job.append(
        text,
        0.0,
        egui::TextFormat {
            font_id: egui::FontId::proportional(size),
            color,
            // Font-defined spacing and kerning only (no artificial tracking).
            extra_letter_spacing: 0.0,
            ..Default::default()
        },
    );
    job
}

/// Paint the Kit app icon at the requested size.
pub fn logo(ui: &mut Ui, size: f32) -> Response {
    let id = egui::Id::new("kit-logo-texture");
    let texture = match ui.ctx().data(|data| data.get_temp::<egui::TextureHandle>(id)) {
        Some(texture) => texture,
        None => {
            let image = image::load_from_memory(include_bytes!("../../packaging/icons/kit-128.png"))
                .expect("valid bundled Kit logo")
                .into_rgba8();
            let pixels = egui::ColorImage::from_rgba_unmultiplied(
                [image.width() as usize, image.height() as usize],
                image.as_raw(),
            );
            let texture = ui.ctx().load_texture("Kit logo", pixels, egui::TextureOptions::LINEAR);
            ui.ctx().data_mut(|data| data.insert_temp(id, texture.clone()));
            texture
        }
    };
    ui.image((texture.id(), Vec2::splat(size)))
}
