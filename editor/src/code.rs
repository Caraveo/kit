//! The x script editor window, with syntax highlighting.

use crate::theme::*;
use egui::text::{LayoutJob, TextFormat};
use egui::{Color32, FontId, Id};

const EDITOR_ID: &str = "x_code_editor";

/// Is the code editor's text field focused (so Ctrl+S saves the script)?
pub fn script_editor_focused(ctx: &egui::Context) -> bool {
    let id = Id::new(EDITOR_ID);
    ctx.memory(|m| m.focused().is_some_and(|f| f == id))
}

fn is_keyword(w: &str) -> bool {
    kit::x::lexer::Kw::from_str(w).is_some_and(|k| !k.is_type())
}

fn is_type(w: &str) -> bool {
    kit::x::lexer::Kw::from_str(w).is_some_and(|k| k.is_type())
}

fn is_module(w: &str) -> bool {
    kit::script::MODULES.contains(&w) || w == "Math"
}

/// Highlight x source into a layout job.
pub fn highlight(src: &str) -> LayoutJob {
    let font = FontId::monospace(13.0);
    let mut job = LayoutJob::default();
    let fmt = |c: Color32| TextFormat { font_id: font.clone(), color: c, ..Default::default() };
    let chars: Vec<(usize, char)> = src.char_indices().collect();
    let mut i = 0;
    let byte = |i: usize| chars.get(i).map(|c| c.0).unwrap_or(src.len());
    while i < chars.len() {
        let c = chars[i].1;
        let start = i;
        let color = if c == '#' {
            while i < chars.len() && chars[i].1 != '\n' {
                i += 1;
            }
            CODE_COMMENT()
        } else if c == '"' || c == '\'' {
            i += 1;
            while i < chars.len() && chars[i].1 != c && chars[i].1 != '\n' {
                if chars[i].1 == '\\' {
                    i += 1;
                }
                i += 1;
            }
            i = (i + 1).min(chars.len());
            CODE_STRING()
        } else if c.is_ascii_digit() {
            while i < chars.len() && (chars[i].1.is_ascii_alphanumeric() || chars[i].1 == '.' || chars[i].1 == '_') {
                i += 1;
            }
            CODE_NUMBER()
        } else if c.is_alphabetic() || c == '_' {
            while i < chars.len() && (chars[i].1.is_alphanumeric() || chars[i].1 == '_') {
                i += 1;
            }
            let w = &src[byte(start)..byte(i)];
            if is_type(w) {
                CODE_TYPE()
            } else if is_keyword(w) {
                CODE_KEYWORD()
            } else if is_module(w) {
                CODE_MODULE()
            } else {
                TEXT()
            }
        } else {
            i += 1;
            if "[](){}".contains(c) {
                LABEL()
            } else {
                if is_light() { MUTED() } else { Color32::from_rgb(0xb8, 0xb0, 0xcc) }
            }
        };
        job.append(&src[byte(start)..byte(i)], 0.0, fmt(color));
    }
    job
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn highlight_covers_all_text() {
        let src = "TAKE Transform # hi\nFLOAT Speed: 2.5\nDISPLAY[\"a\\\"b\"]\n";
        let job = highlight(src);
        assert_eq!(job.text, src);
        let colored: Vec<(String, Color32)> = job
            .sections
            .iter()
            .map(|s| (job.text[s.byte_range.start.0..s.byte_range.end.0].to_string(), s.format.color))
            .collect();
        assert!(colored.contains(&("TAKE".into(), CODE_KEYWORD())));
        assert!(colored.contains(&("Transform".into(), CODE_MODULE())));
        assert!(colored.contains(&("FLOAT".into(), CODE_TYPE())));
        assert!(colored.contains(&("2.5".into(), CODE_NUMBER())));
        assert!(colored.contains(&("# hi".into(), CODE_COMMENT())));
    }
}
