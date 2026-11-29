//! Dimension's look, translated to egui (github.com/Caraveo/dimension, ui/style.css).
#![allow(non_snake_case)]

use std::sync::atomic::{AtomicBool, Ordering};

use egui::{Color32, CornerRadius, FontFamily, FontId, Margin, Shadow, Stroke, TextStyle, Visuals};

/// The dark palette (neutral surfaces, purple accent). The 3D viewport
/// overlays always use it.
pub mod dark {
    use egui::Color32;
    pub const BG: Color32 = Color32::from_rgb(0x18, 0x17, 0x1c);
    pub const TEXT: Color32 = Color32::from_rgb(0xf0, 0xee, 0xf5);
    pub const TEXT_STRONG: Color32 = Color32::from_rgb(0xfa, 0xf9, 0xfc);
    pub const MUTED: Color32 = Color32::from_rgb(0x91, 0x8d, 0x9e);
    pub const LABEL: Color32 = Color32::from_rgb(0xb5, 0xb1, 0xc0);
    pub const ACCENT: Color32 = Color32::from_rgb(0x98, 0x75, 0xf5);
    pub const ACCENT_HOVER: Color32 = Color32::from_rgb(0xaa, 0x8b, 0xff);
    pub const ACCENT_TEXT: Color32 = Color32::from_rgb(0x18, 0x17, 0x1c);
    pub const BADGE_TEXT: Color32 = Color32::from_rgb(0xc2, 0xad, 0xff);
    pub const BADGE_BORDER: Color32 = Color32::from_rgb(0x4a, 0x3f, 0x6b);
    pub const STAGE_BORDER: Color32 = Color32::from_rgb(0x37, 0x34, 0x3f);
    pub const STAGE_BG: Color32 = Color32::from_rgb(0x1b, 0x1a, 0x20);
    pub const CARD: Color32 = Color32::from_rgb(0x20, 0x1f, 0x25);
    pub const CARD_BORDER: Color32 = Color32::from_rgb(0x37, 0x34, 0x3f);
    pub const DOCK_BG: Color32 = Color32::from_rgba_premultiplied(0x27, 0x25, 0x2d, 0xf2);
    pub const DOCK_BORDER: Color32 = Color32::from_rgb(0x37, 0x34, 0x3f);
    pub const DOCK_TEXT: Color32 = Color32::from_rgb(0xb5, 0xb1, 0xc0);
    pub const PRESSED_TEXT: Color32 = Color32::from_rgb(0xd9, 0xcc, 0xff);
    pub const DIALOG_BG: Color32 = Color32::from_rgb(0x29, 0x27, 0x2f);
    pub const DIALOG_BORDER: Color32 = Color32::from_rgb(0x37, 0x34, 0x3f);
    pub const NOTICE_BG: Color32 = Color32::from_rgb(0x29, 0x27, 0x2f);
    pub const NOTICE_BORDER: Color32 = Color32::from_rgb(0x4a, 0x3f, 0x6b);
    pub const FIELD_BG: Color32 = Color32::from_rgb(0x25, 0x24, 0x2b);
    pub const ERROR: Color32 = Color32::from_rgb(0xff, 0x8f, 0xa3);
    pub const WARN: Color32 = Color32::from_rgb(0xff, 0xd0, 0x8a);
    pub const AXIS_X: Color32 = Color32::from_rgb(0xff, 0x9b, 0xb0);
    pub const AXIS_Y: Color32 = Color32::from_rgb(0xa8, 0xf0, 0xc6);
    pub const AXIS_Z: Color32 = Color32::from_rgb(0x9f, 0xc3, 0xff);

    // Syntax colors for the x code editor.
    pub const CODE_KEYWORD: Color32 = Color32::from_rgb(0xc1, 0xa9, 0xff);
    pub const CODE_TYPE: Color32 = Color32::from_rgb(0x8f, 0xc8, 0xff);
    pub const CODE_STRING: Color32 = Color32::from_rgb(0xa8, 0xf0, 0xc6);
    pub const CODE_NUMBER: Color32 = Color32::from_rgb(0xff, 0xc9, 0x8f);
    pub const CODE_COMMENT: Color32 = Color32::from_rgb(0x6e, 0x66, 0x82);
    pub const CODE_MODULE: Color32 = Color32::from_rgb(0xff, 0xa8, 0xd8);
}

/// The light palette.
pub mod light {
    use egui::Color32;
    pub const BG: Color32 = Color32::from_rgb(0xf4, 0xf3, 0xf8);
    pub const TEXT: Color32 = Color32::from_rgb(0x24, 0x21, 0x2d);
    pub const TEXT_STRONG: Color32 = Color32::from_rgb(0x1a, 0x18, 0x22);
    pub const MUTED: Color32 = Color32::from_rgb(0x6f, 0x6b, 0x7a);
    pub const LABEL: Color32 = Color32::from_rgb(0x68, 0x64, 0x73);
    pub const ACCENT: Color32 = Color32::from_rgb(0x76, 0x51, 0xd5);
    pub const ACCENT_HOVER: Color32 = Color32::from_rgb(0x68, 0x42, 0xc4);
    pub const ACCENT_TEXT: Color32 = Color32::from_rgb(0xff, 0xff, 0xff);
    pub const BADGE_TEXT: Color32 = Color32::from_rgb(0x59, 0x34, 0xae);
    pub const BADGE_BORDER: Color32 = Color32::from_rgb(0xd7, 0xcd, 0xf5);
    pub const STAGE_BORDER: Color32 = Color32::from_rgb(0xdd, 0xd9, 0xe7);
    pub const STAGE_BG: Color32 = Color32::from_rgb(0xfa, 0xfa, 0xfc);
    pub const CARD: Color32 = Color32::from_rgb(0xff, 0xff, 0xff);
    pub const CARD_BORDER: Color32 = Color32::from_rgb(0xdd, 0xd9, 0xe7);
    pub const DOCK_BG: Color32 = Color32::from_rgba_premultiplied(0xfc, 0xfc, 0xfd, 0xfa);
    pub const DOCK_BORDER: Color32 = Color32::from_rgb(0xdd, 0xd9, 0xe7);
    pub const DOCK_TEXT: Color32 = Color32::from_rgb(0x68, 0x64, 0x73);
    pub const PRESSED_TEXT: Color32 = Color32::from_rgb(0x59, 0x34, 0xae);
    pub const DIALOG_BG: Color32 = Color32::from_rgb(0xff, 0xff, 0xff);
    pub const DIALOG_BORDER: Color32 = Color32::from_rgb(0xdd, 0xd9, 0xe7);
    pub const NOTICE_BG: Color32 = Color32::from_rgb(0xff, 0xff, 0xff);
    pub const NOTICE_BORDER: Color32 = Color32::from_rgb(0xd7, 0xcd, 0xf5);
    pub const FIELD_BG: Color32 = Color32::from_rgb(0xf7, 0xf6, 0xfa);
    pub const ERROR: Color32 = Color32::from_rgb(0xc4, 0x2b, 0x4b);
    pub const WARN: Color32 = Color32::from_rgb(0xa0, 0x62, 0x00);
    pub const AXIS_X: Color32 = Color32::from_rgb(0xd0, 0x2f, 0x58);
    pub const AXIS_Y: Color32 = Color32::from_rgb(0x1d, 0x93, 0x55);
    pub const AXIS_Z: Color32 = Color32::from_rgb(0x2c, 0x69, 0xd2);
    pub const CODE_KEYWORD: Color32 = Color32::from_rgb(0x6a, 0x3f, 0xd0);
    pub const CODE_TYPE: Color32 = Color32::from_rgb(0x1e, 0x6c, 0xb5);
    pub const CODE_STRING: Color32 = Color32::from_rgb(0x1d, 0x85, 0x48);
    pub const CODE_NUMBER: Color32 = Color32::from_rgb(0xad, 0x5a, 0x00);
    pub const CODE_COMMENT: Color32 = Color32::from_rgb(0x98, 0x90, 0xab);
    pub const CODE_MODULE: Color32 = Color32::from_rgb(0xbb, 0x35, 0x86);
}

static LIGHT: AtomicBool = AtomicBool::new(false);

/// Is the light theme active?
pub fn is_light() -> bool {
    LIGHT.load(Ordering::Relaxed)
}

static VIEWPORT_LIGHT: AtomicBool = AtomicBool::new(false);

/// Colors for overlays drawn on the 3D viewport. They follow the viewport's
/// background (white in light mode unless the scene sets its own), not the panels.
#[allow(dead_code)]
pub mod viewport {
    use super::*;

    /// Is the viewport background light this frame?
    pub fn is_light() -> bool {
        VIEWPORT_LIGHT.load(Ordering::Relaxed)
    }

    pub fn set_light(light: bool) {
        VIEWPORT_LIGHT.store(light, Ordering::Relaxed);
    }

    /// Pick between a color for a light and a dark background.
    pub fn pick(light: Color32, dark: Color32) -> Color32 {
        if is_light() { light } else { dark }
    }

    pub fn BG() -> Color32 {
        pick(light::BG, dark::BG)
    }
    pub fn TEXT() -> Color32 {
        pick(light::TEXT, dark::TEXT)
    }
    pub fn TEXT_STRONG() -> Color32 {
        pick(light::TEXT_STRONG, dark::TEXT_STRONG)
    }
    pub fn MUTED() -> Color32 {
        pick(light::MUTED, dark::MUTED)
    }
    pub fn LABEL() -> Color32 {
        pick(light::LABEL, dark::LABEL)
    }
    pub fn ACCENT() -> Color32 {
        pick(light::ACCENT, dark::ACCENT)
    }
    pub fn ACCENT_HOVER() -> Color32 {
        pick(light::ACCENT_HOVER, dark::ACCENT_HOVER)
    }
    pub fn ACCENT_TEXT() -> Color32 {
        pick(light::ACCENT_TEXT, dark::ACCENT_TEXT)
    }
    pub fn BADGE_TEXT() -> Color32 {
        pick(light::BADGE_TEXT, dark::BADGE_TEXT)
    }
    pub fn BADGE_BORDER() -> Color32 {
        pick(light::BADGE_BORDER, dark::BADGE_BORDER)
    }
    pub fn STAGE_BORDER() -> Color32 {
        pick(light::STAGE_BORDER, dark::STAGE_BORDER)
    }
    pub fn STAGE_BG() -> Color32 {
        pick(light::STAGE_BG, dark::STAGE_BG)
    }
    pub fn CARD() -> Color32 {
        pick(light::CARD, dark::CARD)
    }
    pub fn CARD_BORDER() -> Color32 {
        pick(light::CARD_BORDER, dark::CARD_BORDER)
    }
    pub fn DOCK_BG() -> Color32 {
        pick(light::DOCK_BG, dark::DOCK_BG)
    }
    pub fn DOCK_BORDER() -> Color32 {
        pick(light::DOCK_BORDER, dark::DOCK_BORDER)
    }
    pub fn DOCK_TEXT() -> Color32 {
        pick(light::DOCK_TEXT, dark::DOCK_TEXT)
    }
    pub fn PRESSED_TEXT() -> Color32 {
        pick(light::PRESSED_TEXT, dark::PRESSED_TEXT)
    }
    pub fn DIALOG_BG() -> Color32 {
        pick(light::DIALOG_BG, dark::DIALOG_BG)
    }
    pub fn DIALOG_BORDER() -> Color32 {
        pick(light::DIALOG_BORDER, dark::DIALOG_BORDER)
    }
    pub fn NOTICE_BG() -> Color32 {
        pick(light::NOTICE_BG, dark::NOTICE_BG)
    }
    pub fn NOTICE_BORDER() -> Color32 {
        pick(light::NOTICE_BORDER, dark::NOTICE_BORDER)
    }
    pub fn FIELD_BG() -> Color32 {
        pick(light::FIELD_BG, dark::FIELD_BG)
    }
    pub fn ERROR() -> Color32 {
        pick(light::ERROR, dark::ERROR)
    }
    pub fn WARN() -> Color32 {
        pick(light::WARN, dark::WARN)
    }
    pub fn AXIS_X() -> Color32 {
        pick(light::AXIS_X, dark::AXIS_X)
    }
    pub fn AXIS_Y() -> Color32 {
        pick(light::AXIS_Y, dark::AXIS_Y)
    }
    pub fn AXIS_Z() -> Color32 {
        pick(light::AXIS_Z, dark::AXIS_Z)
    }
    pub fn CODE_KEYWORD() -> Color32 {
        pick(light::CODE_KEYWORD, dark::CODE_KEYWORD)
    }
    pub fn CODE_TYPE() -> Color32 {
        pick(light::CODE_TYPE, dark::CODE_TYPE)
    }
    pub fn CODE_STRING() -> Color32 {
        pick(light::CODE_STRING, dark::CODE_STRING)
    }
    pub fn CODE_NUMBER() -> Color32 {
        pick(light::CODE_NUMBER, dark::CODE_NUMBER)
    }
    pub fn CODE_COMMENT() -> Color32 {
        pick(light::CODE_COMMENT, dark::CODE_COMMENT)
    }
    pub fn CODE_MODULE() -> Color32 {
        pick(light::CODE_MODULE, dark::CODE_MODULE)
    }
}

// Theme-aware colors (functions so they follow the light/dark switch).
pub fn BG() -> Color32 {
    if is_light() { light::BG } else { dark::BG }
}
pub fn TEXT() -> Color32 {
    if is_light() { light::TEXT } else { dark::TEXT }
}
pub fn TEXT_STRONG() -> Color32 {
    if is_light() { light::TEXT_STRONG } else { dark::TEXT_STRONG }
}
pub fn MUTED() -> Color32 {
    if is_light() { light::MUTED } else { dark::MUTED }
}
pub fn LABEL() -> Color32 {
    if is_light() { light::LABEL } else { dark::LABEL }
}
pub fn ACCENT() -> Color32 {
    if is_light() { light::ACCENT } else { dark::ACCENT }
}
pub fn ACCENT_HOVER() -> Color32 {
    if is_light() { light::ACCENT_HOVER } else { dark::ACCENT_HOVER }
}
pub fn ACCENT_TEXT() -> Color32 {
    if is_light() { light::ACCENT_TEXT } else { dark::ACCENT_TEXT }
}
pub fn BADGE_TEXT() -> Color32 {
    if is_light() { light::BADGE_TEXT } else { dark::BADGE_TEXT }
}
pub fn BADGE_BORDER() -> Color32 {
    if is_light() { light::BADGE_BORDER } else { dark::BADGE_BORDER }
}
pub fn STAGE_BORDER() -> Color32 {
    if is_light() { light::STAGE_BORDER } else { dark::STAGE_BORDER }
}
pub fn STAGE_BG() -> Color32 {
    if is_light() { light::STAGE_BG } else { dark::STAGE_BG }
}
pub fn CARD() -> Color32 {
    if is_light() { light::CARD } else { dark::CARD }
}
pub fn CARD_BORDER() -> Color32 {
    if is_light() { light::CARD_BORDER } else { dark::CARD_BORDER }
}
pub fn DOCK_BG() -> Color32 {
    if is_light() { light::DOCK_BG } else { dark::DOCK_BG }
}
pub fn DOCK_BORDER() -> Color32 {
    if is_light() { light::DOCK_BORDER } else { dark::DOCK_BORDER }
}
pub fn DOCK_TEXT() -> Color32 {
    if is_light() { light::DOCK_TEXT } else { dark::DOCK_TEXT }
}
pub fn PRESSED_TEXT() -> Color32 {
    if is_light() { light::PRESSED_TEXT } else { dark::PRESSED_TEXT }
}
pub fn DIALOG_BG() -> Color32 {
    if is_light() { light::DIALOG_BG } else { dark::DIALOG_BG }
}
pub fn DIALOG_BORDER() -> Color32 {
    if is_light() { light::DIALOG_BORDER } else { dark::DIALOG_BORDER }
}
pub fn NOTICE_BG() -> Color32 {
    if is_light() { light::NOTICE_BG } else { dark::NOTICE_BG }
}
pub fn NOTICE_BORDER() -> Color32 {
    if is_light() { light::NOTICE_BORDER } else { dark::NOTICE_BORDER }
}
pub fn FIELD_BG() -> Color32 {
    if is_light() { light::FIELD_BG } else { dark::FIELD_BG }
}
pub fn ERROR() -> Color32 {
    if is_light() { light::ERROR } else { dark::ERROR }
}
pub fn WARN() -> Color32 {
    if is_light() { light::WARN } else { dark::WARN }
}
pub fn AXIS_X() -> Color32 {
    if is_light() { light::AXIS_X } else { dark::AXIS_X }
}
pub fn AXIS_Y() -> Color32 {
    if is_light() { light::AXIS_Y } else { dark::AXIS_Y }
}
pub fn AXIS_Z() -> Color32 {
    if is_light() { light::AXIS_Z } else { dark::AXIS_Z }
}
pub fn CODE_KEYWORD() -> Color32 {
    if is_light() { light::CODE_KEYWORD } else { dark::CODE_KEYWORD }
}
pub fn CODE_TYPE() -> Color32 {
    if is_light() { light::CODE_TYPE } else { dark::CODE_TYPE }
}
pub fn CODE_STRING() -> Color32 {
    if is_light() { light::CODE_STRING } else { dark::CODE_STRING }
}
pub fn CODE_NUMBER() -> Color32 {
    if is_light() { light::CODE_NUMBER } else { dark::CODE_NUMBER }
}
pub fn CODE_COMMENT() -> Color32 {
    if is_light() { light::CODE_COMMENT } else { dark::CODE_COMMENT }
}
pub fn CODE_MODULE() -> Color32 {
    if is_light() { light::CODE_MODULE } else { dark::CODE_MODULE }
}

/// Interface typefaces, bundled (no network): Inter for the interface,
/// JetBrains Mono for code, console and technical values. Both SIL OFL 1.1
/// (licenses in `editor/assets/fonts`).
const INTER_REGULAR: &[u8] = include_bytes!("../assets/fonts/Inter-Regular.ttf");
const INTER_MEDIUM: &[u8] = include_bytes!("../assets/fonts/Inter-Medium.ttf");
const INTER_SEMIBOLD: &[u8] = include_bytes!("../assets/fonts/Inter-SemiBold.ttf");
const JETBRAINS_MONO: &[u8] = include_bytes!("../assets/fonts/JetBrainsMono-Regular.ttf");

/// Inter Medium (weight 500): buttons.
pub fn medium() -> FontFamily {
    FontFamily::Name("Inter Medium".into())
}

/// Inter SemiBold (weight 600): headings and dialog titles.
pub fn semibold() -> FontFamily {
    FontFamily::Name("Inter SemiBold".into())
}

#[allow(dead_code)]
/// Shared spacing scale (logical px): fine, compact, standard, control
/// padding, section, larger section, major separation.
pub mod space {
    pub const XS: f32 = 2.0;
    pub const S: f32 = 4.0;
    pub const M: f32 = 8.0;
    pub const CONTROL: f32 = 12.0;
    pub const SECTION: f32 = 16.0;
    pub const L: f32 = 24.0;
    pub const XL: f32 = 32.0;
}

/// Corner radii: controls, menus and panels, dialogs.
pub mod radius {
    pub const CONTROL: u8 = 6;
    pub const PANEL: u8 = 8;
    pub const DIALOG: u8 = 10;
}

pub fn apply(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    for (name, bytes) in [
        ("Inter", INTER_REGULAR),
        ("Inter Medium", INTER_MEDIUM),
        ("Inter SemiBold", INTER_SEMIBOLD),
        ("JetBrains Mono", JETBRAINS_MONO),
    ] {
        fonts.font_data.insert(name.into(), std::sync::Arc::new(egui::FontData::from_static(bytes)));
    }
    // egui's bundled fonts stay as fallbacks: emoji, and the symbols the
    // editor uses as icons (◆ ▸ ↶ ...) from its monospace font.
    let fallbacks: Vec<String> = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let mono_fallbacks: Vec<String> = fonts.families.get(&FontFamily::Monospace).cloned().unwrap_or_default();
    let with = |first: &str| -> Vec<String> {
        let mut list = vec![first.to_owned()];
        list.extend(fallbacks.iter().cloned());
        list.extend(mono_fallbacks.iter().cloned());
        list.dedup();
        list
    };
    fonts.families.insert(FontFamily::Proportional, with("Inter"));
    fonts.families.insert(medium(), with("Inter Medium"));
    fonts.families.insert(semibold(), with("Inter SemiBold"));
    let mut mono = vec!["JetBrains Mono".to_owned()];
    mono.extend(mono_fallbacks.iter().cloned());
    mono.extend(fallbacks.iter().cloned());
    fonts.families.insert(FontFamily::Monospace, mono);
    ctx.set_fonts(fonts);
    set_light(ctx, is_light());
}

/// Switch between the light and dark theme. Only colors differ between
/// them: fonts, sizes, spacing and radii are identical, so switching never
/// moves or resizes anything.
pub fn set_light(ctx: &egui::Context, light: bool) {
    LIGHT.store(light, Ordering::Relaxed);
    ctx.set_theme(if light { egui::Theme::Light } else { egui::Theme::Dark });
    let mut style = (*ctx.global_style()).clone();
    style.text_styles = [
        (TextStyle::Heading, FontId::new(20.0, semibold())),
        (TextStyle::Body, FontId::new(13.0, FontFamily::Proportional)),
        (TextStyle::Button, FontId::new(13.0, medium())),
        (TextStyle::Small, FontId::new(11.5, FontFamily::Proportional)),
        (TextStyle::Monospace, FontId::new(13.0, FontFamily::Monospace)),
    ]
    .into();
    style.spacing.item_spacing = egui::vec2(space::M, 6.0);
    style.spacing.button_padding = egui::vec2(space::CONTROL, 6.0);
    // Compact control height (28 px); padded buttons reach 28–32 px.
    style.spacing.interact_size.y = 28.0;
    style.spacing.icon_width = 16.0;
    style.spacing.icon_width_inner = 9.0;
    style.spacing.icon_spacing = space::M;
    style.spacing.slider_width = 150.0;
    style.spacing.slider_rail_height = 6.0;
    style.spacing.window_margin = Margin::same(space::SECTION as i8);
    style.spacing.menu_margin = Margin::same(space::S as i8);
    style.spacing.menu_spacing = space::XS;

    let mut v = if light { Visuals::light() } else { Visuals::dark() };
    v.override_text_color = Some(TEXT());
    v.panel_fill = BG();
    v.window_fill = DIALOG_BG();
    v.window_stroke = Stroke::new(1.0, DIALOG_BORDER());
    v.window_corner_radius = CornerRadius::same(radius::DIALOG);
    // Soft, minimal elevation (no heavy glow).
    v.window_shadow =
        Shadow { offset: [0, 8], blur: 28, spread: 0, color: Color32::from_black_alpha(if light { 28 } else { 110 }) };
    v.popup_shadow =
        Shadow { offset: [0, 4], blur: 14, spread: 0, color: Color32::from_black_alpha(if light { 22 } else { 80 }) };
    v.menu_corner_radius = CornerRadius::same(radius::PANEL);
    v.extreme_bg_color = FIELD_BG();
    v.text_edit_bg_color = Some(FIELD_BG());
    v.code_bg_color = FIELD_BG();
    v.faint_bg_color = CARD();
    v.hyperlink_color = ACCENT();
    v.error_fg_color = ERROR();
    v.warn_fg_color = WARN();
    v.selection.bg_fill = if light {
        Color32::from_rgba_unmultiplied(0x76, 0x51, 0xd5, 0x3a)
    } else {
        Color32::from_rgba_unmultiplied(0x98, 0x75, 0xf5, 0x50)
    };
    v.selection.stroke = Stroke::new(1.0, ACCENT());
    v.collapsing_header_frame = false;
    // Filled slider track in the accent color, visible on dark dialogs.
    v.slider_trailing_fill = true;
    v.indent_has_left_vline = false;

    // Surfaces: hover #EEECF4/#302E38, selected #EAE4FA/#39304E,
    // borders #DDD9E7/#37343F, separators #E7E4ED/#302E37.
    let r = CornerRadius::same(radius::CONTROL);
    let border = pick(light, Color32::from_rgb(0xdd, 0xd9, 0xe7), Color32::from_rgb(0x37, 0x34, 0x3f));
    let separator = pick(light, Color32::from_rgb(0xe7, 0xe4, 0xed), Color32::from_rgb(0x30, 0x2e, 0x37));
    let hover = pick(light, Color32::from_rgb(0xee, 0xec, 0xf4), Color32::from_rgb(0x30, 0x2e, 0x38));
    let selected = pick(light, Color32::from_rgb(0xea, 0xe4, 0xfa), Color32::from_rgb(0x39, 0x30, 0x4e));
    let disabled = pick(light, Color32::from_rgb(0xa1, 0x9d, 0xaa), Color32::from_rgb(0x65, 0x61, 0x70));
    v.widgets.noninteractive.bg_fill = CARD();
    v.widgets.noninteractive.weak_bg_fill = CARD();
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, separator);
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, LABEL());
    v.widgets.noninteractive.corner_radius = r;

    v.widgets.inactive.bg_fill = pick(light, Color32::from_rgb(0xdd, 0xd9, 0xe7), Color32::from_rgb(0x3a, 0x37, 0x44)); // slider rails, checkbox boxes
    v.widgets.inactive.weak_bg_fill = FIELD_BG();
    v.widgets.inactive.bg_stroke = Stroke::new(1.0, border);
    v.widgets.inactive.fg_stroke = Stroke::new(1.0, TEXT());
    v.widgets.inactive.corner_radius = r;

    v.widgets.hovered.bg_fill = hover;
    v.widgets.hovered.weak_bg_fill = hover;
    v.widgets.hovered.bg_stroke =
        Stroke::new(1.0, pick(light, Color32::from_rgb(0xc9, 0xc3, 0xd9), Color32::from_rgb(0x4a, 0x46, 0x56)));
    v.widgets.hovered.fg_stroke = Stroke::new(1.0, TEXT_STRONG());
    v.widgets.hovered.corner_radius = r;
    v.widgets.hovered.expansion = 0.0;

    v.widgets.active.bg_fill = selected;
    v.widgets.active.weak_bg_fill = selected;
    v.widgets.active.bg_stroke = Stroke::new(1.0, ACCENT());
    v.widgets.active.fg_stroke = Stroke::new(1.0, PRESSED_TEXT());
    v.widgets.active.corner_radius = r;
    v.widgets.active.expansion = 0.0;

    v.widgets.open = v.widgets.active;
    v.weak_text_color = Some(disabled);
    style.visuals = v;
    ctx.set_global_style(style);
}

fn pick(light: bool, l: Color32, d: Color32) -> Color32 {
    if light { l } else { d }
}

/// A panel surface: 8 px radius, 12 px padding, 1 px border.
pub fn card() -> egui::Frame {
    egui::Frame::new()
        .fill(CARD())
        .stroke(Stroke::new(1.0, CARD_BORDER()))
        .corner_radius(CornerRadius::same(radius::PANEL))
        .inner_margin(Margin::same(space::CONTROL as i8))
}
