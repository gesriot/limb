//! One text in every language of the project.

use std::collections::BTreeMap;

/// Texts by the tag of their language. An empty text is no text.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Text(BTreeMap<String, String>);

impl Text {
    pub fn new(language: &str, text: impl Into<String>) -> Self {
        let mut all = Self::default();
        all.set(language, text);
        all
    }

    pub fn get(&self, language: &str) -> &str {
        self.0.get(language).map_or("", String::as_str)
    }

    /// The text, or that of another language while it is not translated.
    pub fn shown(&self, language: &str) -> &str {
        let text = self.get(language);
        if text.is_empty() {
            self.0.values().next().map_or("", String::as_str)
        } else {
            text
        }
    }

    pub fn set(&mut self, language: &str, text: impl Into<String>) {
        let text = text.into();
        if text.is_empty() {
            self.0.remove(language);
        } else {
            self.0.insert(language.to_owned(), text);
        }
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Texts with their languages.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        let texts = self.0.iter();
        texts.map(|(language, text)| (language.as_str(), text.as_str()))
    }

    pub fn values(&self) -> impl Iterator<Item = &str> {
        self.0.values().map(String::as_str)
    }
}
