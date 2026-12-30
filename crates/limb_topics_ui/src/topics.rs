//! The list of topics on the left.

use std::sync::Arc;

use egui::{Align, Button, Key, Label, Layout, RichText, ScrollArea, TextEdit, Ui};
use limb_topics::{Catalog, GREETING, Kind, Severity, Topic, Topics, worst};

use crate::{
    Editor, Focus, Version,
    cache::Cached,
    naming::What,
    pick::{Choice, Pick},
    severity_color,
};

type Shown = (String, Option<String>, String, Version);

#[derive(Default)]
pub struct TopicList {
    pub query: String,
    visible: Cached<Shown, Vec<Line>>,
    /// Bring the chosen topic into view.
    pub scroll: bool,
}

#[derive(Clone, PartialEq, Eq)]
enum Line {
    Head(&'static str),
    Topic(String),
}

impl TopicList {
    pub fn show_chosen(&mut self) {
        self.scroll = true;
        self.query.clear();
    }
}

enum Action {
    Choose(String),
    Name(What),
    Delete(String),
}

impl Editor {
    pub(crate) fn topics_ui(&mut self, ui: &mut Ui, topics: &mut Topics, catalog: &Catalog) {
        ui.horizontal(|ui| {
            ui.menu_button("+", |ui| {
                for (kind, text, hint) in [
                    (Kind::Topic, "Topic", "Something the player can ask about"),
                    (
                        Kind::Call,
                        "Call",
                        "Lines a script asks for by name: a shout, a refusal to trade",
                    ),
                ] {
                    if ui.button(text).on_hover_text(hint).clicked() {
                        self.start_naming(What::Topic(kind));
                        ui.close();
                    }
                }
            });
            ui.add(
                TextEdit::singleline(&mut self.topic_list.query)
                    .hint_text("Filter")
                    .desired_width(f32::INFINITY),
            );
        });
        ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
            ui.add_space(4.0);
            let width = ui.available_width() - 8.0;
            let people = catalog.people.keys().map(|id| Choice {
                id,
                note: catalog.person_name(&self.language, id),
            });
            let picked = Pick {
                salt: "topics-person",
                current: self.person.as_deref(),
                blank: Some("everybody"),
                width,
                free: false,
            }
            .show(ui, people);
            if let Some(person) = picked {
                self.look_as(person);
            }
            ui.weak("What can be said by");
            ui.separator();
            ui.with_layout(Layout::top_down_justified(Align::Min), |ui| {
                self.topic_rows(ui, topics, catalog);
            });
        });
    }

    pub(crate) fn look_as(&mut self, person: Option<String>) {
        self.person = person;
        self.refusal = None;
        self.answer_tree.scroll = true;
    }

    fn visible_topics(&mut self, topics: &Topics, catalog: &Catalog) -> Arc<Vec<Line>> {
        let query = self.topic_list.query.trim().to_lowercase();
        let language = self.language.clone();
        let key = (
            query.clone(),
            self.person.clone(),
            language.clone(),
            self.version(),
        );
        let person = self.person.as_ref().and_then(|id| catalog.people.get(id));
        let shown = |id: &str, topic: &Topic| {
            (query.is_empty()
                || id.contains(&query)
                || topic
                    .name
                    .values()
                    .any(|it| it.to_lowercase().contains(&query)))
                && person.is_none_or(|person| {
                    let mut answers = topic.answers.iter();
                    answers.any(|answer| person.could_say(answer))
                })
        };
        self.topic_list.visible.get(key, || {
            let mut lines = Vec::new();
            for (kind, head) in [
                (Kind::Greeting, None),
                (Kind::Topic, Some("Topics")),
                (Kind::Call, Some("Calls")),
            ] {
                let mut found: Vec<_> = topics
                    .of(kind)
                    .filter(|(id, topic)| shown(id, topic))
                    .map(|(id, topic)| (topic.name.shown(&language).to_lowercase(), id.to_owned()))
                    .collect();
                found.sort();
                if !found.is_empty() {
                    lines.extend(head.map(Line::Head));
                }
                lines.extend(found.into_iter().map(|(_, id)| Line::Topic(id)));
            }
            lines
        })
    }

    fn topic_rows(&mut self, ui: &mut Ui, topics: &mut Topics, catalog: &Catalog) {
        let shown = self.visible_topics(topics, catalog);
        let problems = self.problems(topics, catalog);
        let worst = worst(&problems);
        let height = ui.spacing().interact_size.y - 2.0;
        let step = height + ui.spacing().item_spacing.y;
        let mut area = ScrollArea::vertical()
            .id_salt("topics-rows")
            .auto_shrink(false);
        let chosen = Line::Topic(self.topic.clone());
        if std::mem::take(&mut self.topic_list.scroll)
            && let Some(row) = shown.iter().position(|line| *line == chosen)
        {
            let top = row as f32 * step - ui.available_height() / 2.0;
            area = area.vertical_scroll_offset(top.max(0.0));
        }
        let mut action = None;
        area.show_rows(ui, height, shown.len(), |ui, rows| {
            for line in &shown[rows] {
                let id = match line {
                    Line::Head(text) => {
                        ui.horizontal(|ui| {
                            ui.set_height(height);
                            ui.add(Label::new(RichText::new(*text).small().weak()));
                        });
                        continue;
                    }
                    Line::Topic(id) => id,
                };
                let name = self.names(topics, catalog).topic(id).to_owned();
                let mut text = RichText::new(name);
                match worst.get(id.as_str()) {
                    Some(severity) if *severity != Severity::Translation => {
                        text = text.color(severity_color(ui, *severity));
                    }
                    _ => {}
                }
                let label = Button::selectable(*line == chosen, text).truncate();
                let response = ui.add(label.min_size([0.0, height].into()));
                let response = response.on_hover_text(id);
                if response.clicked() || response.secondary_clicked() {
                    action = Some(Action::Choose(id.clone()));
                }
                response.context_menu(|ui| {
                    let mut item = |enabled: bool, text: &str, value: Action| {
                        if ui.add_enabled(enabled, Button::new(text)).clicked() {
                            action = Some(value);
                            ui.close();
                        }
                    };
                    let free = id != GREETING;
                    item(true, "New topic", Action::Name(What::Topic(Kind::Topic)));
                    item(free, "Change ID", Action::Name(What::Id(id.clone())));
                    item(free, "Delete", Action::Delete(id.clone()));
                });
            }
        });
        if let Some(action) = action {
            self.topic_action(topics, action);
        }
    }

    fn topic_action(&mut self, topics: &mut Topics, action: Action) {
        self.focus = Focus::List;
        match action {
            Action::Choose(id) => {
                self.on_entry = false;
                self.choose_topic(&id);
            }
            Action::Name(what) => self.start_naming(what),
            Action::Delete(id) => {
                self.choose_topic(&id);
                self.edit_all(topics, "Delete Topic", None, |topics| {
                    topics.remove_topic(&id);
                });
            }
        }
    }

    /// Keys for the list of topics.
    pub(crate) fn topic_keys(&mut self, ui: &Ui, topics: &mut Topics, catalog: &Catalog) {
        let pressed = |key| ui.input(|input| input.key_pressed(key));
        if pressed(Key::Insert) {
            self.start_naming(What::Topic(Kind::Topic));
        } else if self.topic != GREETING && pressed(Key::F2) {
            self.start_naming(What::Id(self.topic.clone()));
        } else if self.topic != GREETING && pressed(Key::Delete) {
            self.topic_action(topics, Action::Delete(self.topic.clone()));
        }
        if pressed(Key::ArrowRight) {
            self.focus = Focus::Tree;
        }
        let step = i32::from(pressed(Key::ArrowDown)) - i32::from(pressed(Key::ArrowUp));
        if step != 0 {
            let shown = self.visible_topics(topics, catalog);
            let ids = shown.iter().filter_map(|line| match line {
                Line::Topic(id) => Some(id),
                Line::Head(_) => None,
            });
            let ids: Vec<&String> = ids.collect();
            let row = ids.iter().position(|id| **id == self.topic);
            let next = row.map_or(0, |row| row.saturating_add_signed(step as isize));
            if let Some(id) = ids.get(next) {
                self.on_entry = false;
                self.choose_topic(id);
                self.topic_list.scroll = true;
            }
        }
    }
}
