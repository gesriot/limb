//! Undo and redo.

use crate::Topics;

/// More steps than this are forgotten.
const STEPS: usize = 200;

/// Where an edit happened, to show it again on undo.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Place {
    pub topic: Option<String>,
    /// The ID of the answer.
    pub answer: Option<String>,
    /// The quest and the journal entry, when the journal was edited.
    pub quest: Option<String>,
    pub entry: Option<String>,
}

#[derive(Clone, Debug)]
struct Step {
    label: &'static str,
    place: Place,
    /// Edits in one field join while nothing else happens.
    field: Option<&'static str>,
    /// The content on the other side of the step.
    topics: Topics,
}

#[derive(Clone, Debug, Default)]
pub struct History {
    undo: Vec<Step>,
    redo: Vec<Step>,
    version: u64,
    closed: bool,
}

impl History {
    /// Run an edit and remember how to take it back. An edit that changes
    /// nothing leaves no step. `field` is set while the user types or drags:
    /// such edits join into one step.
    pub fn edit<R>(
        &mut self,
        topics: &mut Topics,
        label: &'static str,
        place: Place,
        field: Option<&'static str>,
        change: impl FnOnce(&mut Topics) -> R,
    ) -> R {
        let before = topics.clone();
        let result = change(topics);
        if *topics == before {
            return result;
        }
        let joins = !self.closed
            && self.redo.is_empty()
            && field.is_some()
            && self
                .undo
                .last()
                .is_some_and(|step| step.field == field && step.place == place);
        self.version += 1;
        self.closed = false;
        if !joins {
            self.redo.clear();
            self.undo.push(Step {
                label,
                place,
                field,
                topics: before,
            });
            if self.undo.len() > STEPS {
                self.undo.remove(0);
            }
        }
        result
    }

    /// The next edit starts a step of its own.
    pub fn close(&mut self) {
        self.closed = true;
    }

    pub fn undo(&mut self, topics: &mut Topics) -> Option<Place> {
        let step = self.undo.pop()?;
        let place = step.place.clone();
        let back = self.turn(topics, step);
        self.redo.push(back);
        Some(place)
    }

    pub fn redo(&mut self, topics: &mut Topics) -> Option<Place> {
        let step = self.redo.pop()?;
        let place = step.place.clone();
        let back = self.turn(topics, step);
        self.undo.push(back);
        Some(place)
    }

    fn turn(&mut self, topics: &mut Topics, mut step: Step) -> Step {
        self.closed = true;
        self.version += 1;
        std::mem::swap(topics, &mut step.topics);
        step
    }

    pub fn undo_label(&self) -> Option<&'static str> {
        self.undo.last().map(|step| step.label)
    }

    pub fn redo_label(&self) -> Option<&'static str> {
        self.redo.last().map(|step| step.label)
    }

    /// Another number after every change, for values worked out from the
    /// content.
    pub fn version(&self) -> u64 {
        self.version
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Answer, GREETING};

    fn write(history: &mut History, topics: &mut Topics, id: &str, text: &str) {
        history.edit(
            topics,
            "Edit Text",
            Place::default(),
            Some("text"),
            |topics| {
                topics.edit_answer(id, |answer| answer.text.set("en", text));
            },
        );
    }

    #[test]
    fn typing_is_one_step_until_something_else_happens() {
        let mut topics = Topics::default();
        let id = topics.insert_answer(GREETING, None, Answer::default());
        let id = id.unwrap_or_default();
        let saved = topics.clone();
        let mut history = History::default();
        write(&mut history, &mut topics, &id, "a");
        write(&mut history, &mut topics, &id, "ab");
        write(&mut history, &mut topics, &id, "ab");
        history.close();
        write(&mut history, &mut topics, &id, "abc");
        let last = topics.clone();
        let text = |topics: &Topics| {
            let answer = topics.answer(&id).map(|(_, answer)| answer.text.get("en"));
            answer.unwrap_or_default().to_owned()
        };
        history.undo(&mut topics);
        assert_eq!(text(&topics), "ab");
        history.undo(&mut topics);
        assert_eq!(topics, saved);
        assert_eq!(history.undo(&mut topics), None);
        history.redo(&mut topics);
        history.redo(&mut topics);
        assert_eq!(topics, last);
        assert_eq!(history.redo(&mut topics), None);
    }
}
