//! A word in names, texts, conditions and effects.

use egui::{CursorIcon, Label, ScrollArea, Sense, TextEdit, Ui};
use limb_topics::{Place, Text, Topics};

use crate::{Editor, Version, cache::Cached, describe::one_line};

#[derive(Default)]
pub struct Find {
    started: bool,
    query: String,
    found: Cached<(String, Version), Vec<Found>>,
}

struct Found {
    place: Place,
    line: String,
}

impl Find {
    pub fn start(&mut self) {
        self.started = false;
    }
}

/// More than this is not worth reading.
const LIMIT: usize = 1000;

fn find(topics: &Topics, query: &str) -> Vec<Found> {
    let mut found = Vec::new();
    // One letter is in everything.
    if query.chars().count() < 2 {
        return found;
    }
    let in_line = |text: &str| text.to_lowercase().contains(query);
    let in_text = |text: &Text| text.values().find(|it| in_line(it)).map(one_line);
    for (id, topic) in topics.topics() {
        let mut add = |answer: Option<&str>, line: String| {
            let place = Place {
                topic: Some(id.to_owned()),
                answer: answer.map(str::to_owned),
                ..Place::default()
            };
            found.push(Found {
                place,
                line: format!("{id}: {line}"),
            });
        };
        if in_line(id) {
            add(None, "the topic".to_owned());
        } else if let Some(name) = in_text(&topic.name) {
            add(None, name);
        }
        for source in topic.conditions.iter().filter(|it| in_line(it)) {
            add(None, one_line(source));
        }
        for answer in &topic.answers {
            let own = answer.id == query;
            if own || in_text(&answer.text).is_some() {
                let text = in_text(&answer.text);
                add(Some(&answer.id), text.unwrap_or_else(|| answer.id.clone()));
            }
            for choice in &answer.choices {
                if let Some(text) = in_text(&choice.text) {
                    add(Some(&answer.id), format!("choice {text}"));
                }
            }
            for source in answer.conditions.iter().chain(&answer.effects) {
                let entry = topics
                    .journal()
                    .iter()
                    .find(|(key, _)| source.contains(key.as_str()))
                    .and_then(|(_, text)| in_text(text));
                if let Some(text) = entry {
                    add(Some(&answer.id), format!("journal {text}"));
                } else if in_line(source) {
                    add(Some(&answer.id), one_line(source));
                }
            }
        }
        if found.len() >= LIMIT {
            break;
        }
    }
    found
}

impl Editor {
    pub(crate) fn find_ui(&mut self, ui: &mut Ui, topics: &Topics) {
        let field = ui.add(
            TextEdit::singleline(&mut self.find.query)
                .hint_text("In names, texts, conditions and effects")
                .desired_width(f32::INFINITY),
        );
        if !std::mem::replace(&mut self.find.started, true) {
            field.request_focus();
        }
        let query = self.find.query.trim().to_lowercase();
        let key = (query.clone(), self.version());
        let found = self.find.found.get(key, || find(topics, &query));
        ui.weak(match found.len() {
            LIMIT.. => format!("The first {LIMIT} places"),
            count => format!("{count} places"),
        });
        let mut target = None;
        let height = ui.spacing().interact_size.y - 4.0;
        ScrollArea::vertical()
            .id_salt("topics-found")
            .auto_shrink(false)
            .show_rows(ui, height, found.len(), |ui, rows| {
                for found in &found[rows] {
                    let line = Label::new(&found.line).truncate();
                    let line = line.sense(Sense::click()).selectable(false);
                    let response = ui.add(line).on_hover_cursor(CursorIcon::PointingHand);
                    if response.clicked() {
                        target = Some(found.place.clone());
                    }
                }
            });
        if let Some(target) = target {
            self.go_to(topics, &target);
        }
    }
}
