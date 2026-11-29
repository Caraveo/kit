//! A Hook's project settings form (`config_schema` in `hook.toml`).
//!
//! Kit draws the form natively from this description, so a Hook brings its
//! own interface without editor code. Values are stored per project in
//! `hooks.settings.toml` under a table named after the Hook.
//!
//! ```toml
//! [[section]]
//! id = "application"
//! title = "Application"
//!
//! [[section.field]]
//! id = "app_id"
//! label = "Steam App ID"
//! type = "text"
//! required = true
//! pattern = "^[0-9]{1,10}$"
//! ```

use serde::{Deserialize, Serialize};

use crate::protocol::{CheckStatus, Fulfilment};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ConfigSchema {
    #[serde(rename = "section")]
    pub sections: Vec<Section>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Section {
    pub id: String,
    pub title: String,
    pub description: String,
    #[serde(rename = "field")]
    pub fields: Vec<Field>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FieldType {
    #[default]
    Text,
    Multiline,
    Number,
    Bool,
    /// One of `options`.
    Choice,
    /// Any of `options`.
    MultiChoice,
    /// Free list of short strings (one per line in the form).
    List,
    /// A file or folder inside the project.
    Path,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FieldOption {
    pub value: String,
    pub label: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Field {
    pub id: String,
    pub label: String,
    #[serde(rename = "type")]
    pub kind: FieldType,
    pub help: String,
    pub placeholder: String,
    pub required: bool,
    /// Regular-expression-free pattern check: `digits`, `id` or empty.
    pub format: String,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub max_length: Option<usize>,
    pub options: Vec<FieldOption>,
    pub default: Option<toml::Value>,
    /// Filled from the project when empty: `project.title`, `project.version`.
    pub default_from: String,
    /// Where the value ends up.
    pub fulfilment: Option<Fulfilment>,
    /// Official documentation or the partner-site page for this field.
    pub url: String,
    /// Show only when this `section.field` bool is on.
    pub visible_if: String,
}

impl ConfigSchema {
    pub fn parse(text: &str) -> Result<Self, String> {
        let s: Self = toml::from_str(text).map_err(|e| format!("config schema: {e}"))?;
        for section in &s.sections {
            if section.id.is_empty() || section.fields.iter().any(|f| f.id.is_empty()) {
                return Err("config schema: every section and field needs an id".into());
            }
        }
        Ok(s)
    }

    pub fn field(&self, key: &str) -> Option<&Field> {
        let (section, field) = key.split_once('.')?;
        self.sections.iter().find(|s| s.id == section)?.fields.iter().find(|f| f.id == field)
    }
}

/// A problem with one settings value.
#[derive(Clone, Debug, PartialEq)]
pub struct FieldProblem {
    pub key: String,
    pub status: CheckStatus,
    pub message: String,
}

fn is_empty(v: Option<&toml::Value>) -> bool {
    match v {
        None => true,
        Some(toml::Value::String(s)) => s.trim().is_empty(),
        Some(toml::Value::Array(a)) => a.is_empty(),
        _ => false,
    }
}

/// Check `settings` (the Hook's table) against the schema: required fields,
/// formats, ranges, lengths and choices. Hidden fields are skipped.
pub fn validate(schema: &ConfigSchema, settings: &toml::Table) -> Vec<FieldProblem> {
    let get = |key: &str| -> Option<&toml::Value> {
        let (s, f) = key.split_once('.')?;
        settings.get(s)?.as_table()?.get(f)
    };
    let mut out = Vec::new();
    for section in &schema.sections {
        for f in &section.fields {
            if !f.visible_if.is_empty() && !get(&f.visible_if).and_then(toml::Value::as_bool).unwrap_or(false) {
                continue;
            }
            let key = format!("{}.{}", section.id, f.id);
            let v = get(&key);
            let problem = |status, message: String| FieldProblem { key: key.clone(), status, message };
            if is_empty(v) {
                if f.required {
                    out.push(problem(CheckStatus::Missing, format!("{} is required.", f.label)));
                }
                continue;
            }
            let v = v.unwrap();
            match (f.kind, v) {
                (FieldType::Number, toml::Value::Integer(_) | toml::Value::Float(_)) => {
                    let n = v.as_float().or_else(|| v.as_integer().map(|i| i as f64)).unwrap_or(0.0);
                    if f.min.is_some_and(|m| n < m) || f.max.is_some_and(|m| n > m) {
                        out.push(problem(CheckStatus::NeedsAttention, format!("{} is out of range.", f.label)));
                    }
                }
                (FieldType::Bool, toml::Value::Boolean(_)) => {}
                (FieldType::Choice, toml::Value::String(s)) => {
                    if !f.options.iter().any(|o| &o.value == s) {
                        out.push(problem(CheckStatus::NeedsAttention, format!("{} has an unknown choice.", f.label)));
                    }
                }
                (FieldType::MultiChoice, toml::Value::Array(items)) => {
                    if items.iter().any(|i| !i.as_str().is_some_and(|s| f.options.iter().any(|o| o.value == s))) {
                        out.push(problem(CheckStatus::NeedsAttention, format!("{} has an unknown choice.", f.label)));
                    }
                }
                (FieldType::List, toml::Value::Array(_)) => {}
                (FieldType::Text | FieldType::Multiline | FieldType::Path | FieldType::List, toml::Value::String(s)) => {
                    let s = s.trim();
                    if f.max_length.is_some_and(|m| s.chars().count() > m) {
                        out.push(problem(
                            CheckStatus::NeedsAttention,
                            format!("{} is longer than {} characters.", f.label, f.max_length.unwrap()),
                        ));
                    }
                    let ok = match f.format.as_str() {
                        "digits" => s.chars().all(|c| c.is_ascii_digit()) && s.len() <= 10,
                        "id" => s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.'),
                        _ => true,
                    };
                    if !ok {
                        out.push(problem(CheckStatus::NeedsAttention, format!("{} isn't in the right format.", f.label)));
                    }
                    if f.kind == FieldType::Path && (s.contains("..") || std::path::Path::new(s).is_absolute()) {
                        out.push(problem(
                            CheckStatus::NeedsAttention,
                            format!("{} must be a path inside the project.", f.label),
                        ));
                    }
                }
                _ => out.push(problem(CheckStatus::NeedsAttention, format!("{} has the wrong kind of value.", f.label))),
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCHEMA: &str = r#"
[[section]]
id = "application"
title = "Application"
[[section.field]]
id = "app_id"
label = "Steam App ID"
required = true
format = "digits"
[[section.field]]
id = "branch"
label = "Branch"
type = "choice"
options = [{ value = "beta", label = "beta" }]
[[section]]
id = "features"
title = "Steamworks"
[[section.field]]
id = "cloud"
label = "Steam Cloud"
type = "bool"
[[section.field]]
id = "cloud_quota"
label = "Cloud quota (MB)"
type = "number"
min = 1
required = true
visible_if = "features.cloud"
"#;

    fn settings(text: &str) -> toml::Table {
        toml::from_str(text).unwrap()
    }

    #[test]
    fn reports_missing_and_malformed_values() {
        let schema = ConfigSchema::parse(SCHEMA).unwrap();
        let p = validate(&schema, &settings(""));
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].key, "application.app_id");
        assert_eq!(p[0].status, CheckStatus::Missing);

        let p = validate(&schema, &settings("[application]\napp_id = \"48a\"\nbranch = \"live\"\n"));
        assert_eq!(p.len(), 2, "{p:?}");
        assert!(validate(&schema, &settings("[application]\napp_id = \"480\"\nbranch = \"beta\"\n")).is_empty());
    }

    #[test]
    fn hidden_fields_are_skipped() {
        let schema = ConfigSchema::parse(SCHEMA).unwrap();
        let base = "[application]\napp_id = \"480\"\n";
        assert!(validate(&schema, &settings(base)).is_empty());
        let p = validate(&schema, &settings(&format!("{base}[features]\ncloud = true\n")));
        assert_eq!(p[0].key, "features.cloud_quota");
        assert!(schema.field("features.cloud").is_some());
    }
}
