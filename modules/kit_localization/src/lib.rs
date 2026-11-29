//! Native localization primitives shared by the editor and Kit games.
//!
//! Catalogs use stable message identifiers and UTF-8 JSON objects. The
//! runtime intentionally has no network or account dependency; callers choose
//! how catalogs are loaded and keep editor and game locales independent.

use kit_core::{App, Module};
use serde::Deserialize;
use std::collections::BTreeMap;

pub const DEFAULT_LOCALE: &str = "en-US";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Catalog {
    messages: BTreeMap<String, String>,
}

impl Catalog {
    pub fn from_json(text: &str) -> Result<Self, String> {
        let messages: BTreeMap<String, String> =
            serde_json::from_str(text).map_err(|error| format!("translation catalog: {error}"))?;
        Ok(Self { messages })
    }

    pub fn from_messages(messages: impl IntoIterator<Item = (String, String)>) -> Self {
        Self { messages: messages.into_iter().collect() }
    }

    pub fn get(&self, id: &str) -> Option<&str> {
        self.messages.get(id).map(String::as_str)
    }

    pub fn is_empty(&self) -> bool {
        self.messages.is_empty()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Localizer {
    locale: String,
    fallback: String,
    catalogs: BTreeMap<String, Catalog>,
}

impl Localizer {
    pub fn new(locale: impl Into<String>) -> Self {
        Self { locale: locale.into(), fallback: DEFAULT_LOCALE.into(), catalogs: BTreeMap::new() }
    }

    pub fn locale(&self) -> &str {
        &self.locale
    }

    pub fn set_locale(&mut self, locale: impl Into<String>) {
        self.locale = locale.into();
    }

    pub fn set_fallback(&mut self, locale: impl Into<String>) {
        self.fallback = locale.into();
    }

    pub fn insert(&mut self, locale: impl Into<String>, catalog: Catalog) {
        self.catalogs.insert(locale.into(), catalog);
    }

    pub fn translate(&self, id: &str) -> String {
        self.translate_with(id, &[])
    }

    pub fn translate_with(&self, id: &str, values: &[(&str, &str)]) -> String {
        let template = self
            .catalogs
            .get(&self.locale)
            .and_then(|catalog| catalog.get(id))
            .or_else(|| self.catalogs.get(&self.fallback).and_then(|catalog| catalog.get(id)))
            .unwrap_or(id);
        format_message(template, values)
    }
}

fn format_message(template: &str, values: &[(&str, &str)]) -> String {
    values.iter().fold(template.to_owned(), |message, (name, value)| {
        message.replace(&format!("{{{name}}}"), value)
    })
}

#[derive(Clone, Debug, Deserialize)]
#[serde(untagged)]
enum CatalogInput {
    Messages(BTreeMap<String, String>),
    Wrapped { messages: BTreeMap<String, String> },
}

impl CatalogInput {
    fn into_catalog(self) -> Catalog {
        let messages = match self {
            Self::Messages(messages) | Self::Wrapped { messages } => messages,
        };
        Catalog { messages }
    }
}

/// Native localization module. The editor and runtime may insert catalogs
/// into the `Localizer` resource without requiring a service or Circuit.
#[derive(Clone, Debug)]
pub struct LocalizationModule {
    pub locale: String,
}

impl Default for LocalizationModule {
    fn default() -> Self {
        Self { locale: DEFAULT_LOCALE.into() }
    }
}

impl Module for LocalizationModule {
    fn name(&self) -> &'static str {
        "localization"
    }

    fn build(&self, app: &mut App) {
        app.world.insert_resource(Localizer::new(self.locale.clone()));
    }
}

pub fn catalog_from_json(text: &str) -> Result<Catalog, String> {
    let input: CatalogInput =
        serde_json::from_str(text).map_err(|error| format!("translation catalog: {error}"))?;
    Ok(input.into_catalog())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_locale_then_fallback_then_identifier() {
        let mut localizer = Localizer::new("es-MX");
        localizer.insert("en-US", Catalog::from_messages([(String::from("editor.save"), String::from("Save"))]));
        localizer.insert(
            "es-MX",
            Catalog::from_messages([(String::from("editor.greeting"), String::from("Hello, {name}!"))]),
        );
        assert_eq!(localizer.translate_with("editor.greeting", &[("name", "Kit")]), "Hello, Kit!");
        assert_eq!(localizer.translate("editor.save"), "Save");
        assert_eq!(localizer.translate("editor.missing"), "editor.missing");
    }

    #[test]
    fn accepts_plain_and_wrapped_catalogs() {
        assert_eq!(catalog_from_json(r#"{"editor.save":"Save"}"#).unwrap().get("editor.save"), Some("Save"));
        assert_eq!(
            catalog_from_json(r#"{"messages":{"editor.save":"Save"}}"#).unwrap().get("editor.save"),
            Some("Save")
        );
    }
}
