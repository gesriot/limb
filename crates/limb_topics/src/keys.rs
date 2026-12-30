//! Fluent keys of the texts. They follow from the path of the file and the
//! IDs in it, so the file itself does not repeat them.

use std::fmt::Write as _;

use limb_assets::AssetPath;

use crate::{files::EXTENSION, topics::QUEST};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Keys {
    scope: String,
}

impl Keys {
    /// The whole path counts, not only the name: `inn/bar.topics.ron` and
    /// `port/bar.topics.ron` do not share texts.
    pub fn new(address: &AssetPath) -> Self {
        let path = address.to_string();
        let stem = path.strip_suffix(EXTENSION).unwrap_or(&path);
        let plain = |c: u8| c.is_ascii_lowercase() || c.is_ascii_digit();
        if let Some(simple) = stem.strip_prefix("topics/")
            && simple.bytes().all(plain)
        {
            return Self {
                scope: simple.to_owned(),
            };
        }
        let mut scope = "asset-".to_owned();
        for byte in stem.bytes() {
            if plain(byte) {
                scope.push(byte.into());
            } else {
                let _ = write!(scope, "-{byte:02x}");
            }
        }
        Self { scope }
    }

    /// The name of the .ftl file for the texts.
    pub fn file(&self) -> String {
        format!("topics-{}.ftl", self.scope)
    }

    pub fn name(&self, topic: &str) -> String {
        format!("topics-{}-{topic}-name", self.scope)
    }

    pub fn answer(&self, topic: &str, answer: &str) -> String {
        format!("topics-{}-{topic}-{answer}", self.scope)
    }

    pub fn choice(&self, topic: &str, answer: &str, choice: &str) -> String {
        format!("topics-{}-{topic}-{answer}-{choice}", self.scope)
    }

    /// The title of a quest that began in this file.
    pub fn quest(&self, quest: &str) -> String {
        format!("topics-{}-{QUEST}-{quest}", self.scope)
    }

    /// A key for a new journal entry.
    pub fn journal(&self, taken: impl Fn(&str) -> bool) -> String {
        let mut keys = (1..).map(|number| format!("topics-{}-journal-{number}", self.scope));
        keys.find(|key| !taken(key)).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_keep_texts_apart() -> Result<(), limb_assets::AssetError> {
        let keys =
            |path: &str| -> Result<Keys, limb_assets::AssetError> { Ok(Keys::new(&path.parse()?)) };
        let plain = keys("topics/harbor.topics.ron")?;
        assert_eq!(plain.answer("bell", "a12"), "topics-harbor-bell-a12");
        assert_eq!(plain.file(), "topics-harbor.ftl");
        assert_ne!(plain, keys("harbor.topics.ron")?);
        assert_ne!(
            keys("topics/a/b.topics.ron")?,
            keys("topics/a_b.topics.ron")?
        );
        Ok(())
    }
}
