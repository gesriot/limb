use std::collections::{BTreeMap, BTreeSet};

use limb_scene::Uuid;
use serde::{Deserialize, Serialize};

use crate::{Fact, GameplayError};

/// Persistent knowledge for one speaker. Keys under visits/closed are
/// canonical asset paths, not scene-local entity indices.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DialogueMemory {
    pub values: BTreeMap<String, Fact>,
    pub visits: BTreeMap<String, BTreeMap<String, u64>>,
    pub closed: BTreeMap<String, BTreeSet<String>>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DialogueCheck {
    pub name: String,
    pub difficulty: f64,
    pub success: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DialogueActive {
    pub path: String,
    pub speaker: Uuid,
    /// In a talk about topics, the ID of the answer.
    pub node: String,
    pub check: Option<DialogueCheck>,
    /// Values in the text of a topic, as they were when it was said.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub args: BTreeMap<String, Fact>,
    /// The player has picked a reply that led nowhere, so topics are open.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub replied: bool,
    /// The choices that led here from the first menu. The player can go back.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub trail: Vec<DialogueStep>,
}

/// A node with choices and the one the player took there.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DialogueStep {
    pub node: String,
    pub choice: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DialogueSave {
    pub active: Option<DialogueActive>,
    pub memories: BTreeMap<Uuid, DialogueMemory>,
    /// Topics the player has heard of, by the path of their file.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub topics: BTreeMap<String, BTreeSet<String>>,
}

impl DialogueSave {
    pub(crate) fn validate(&self) -> Result<(), GameplayError> {
        let infinite = |value: &Fact| matches!(value, Fact::Number(value) if !value.is_finite());
        if let Some(active) = &self.active {
            let invalid = |problem| GameplayError::InvalidDialogueSnapshot {
                speaker: active.speaker,
                problem,
            };
            let check = active.check.as_ref();
            if check.is_some_and(|check| !check.difficulty.is_finite()) {
                return Err(invalid("the check difficulty is not finite"));
            }
            if active.args.values().any(infinite) {
                return Err(invalid("a number in the text is not finite"));
            }
        }
        for (&speaker, memory) in &self.memories {
            if memory.values.values().any(infinite) {
                return Err(GameplayError::InvalidDialogueSnapshot {
                    speaker,
                    problem: "a remembered number is not finite",
                });
            }
        }
        Ok(())
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.active.is_none() && self.memories.is_empty() && self.topics.is_empty()
    }
}
