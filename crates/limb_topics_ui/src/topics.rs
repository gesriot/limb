//! The list of topics on the left.

use std::{collections::BTreeSet, sync::Arc};

use egui::{
    Align, Button, Color32, Key, Label, Layout, RichText, ScrollArea, Sense, TextEdit, Ui, vec2,
};
use limb_topics::{Catalog, GREETING, Kind, Severity, Target, Topic, Topics, worst};

use crate::{
    Editor, Focus, Part, Version,
    cache::Cached,
    describe::{EMPTY, one_line},
    naming::What,
    pick::{Choice, Pick},
    severity_color,
    tree::{self, Builder, Row, fold_sign},
};

/// How far to the right what is inside stands.
const INDENT: f32 = 14.0;

type Shown = (String, Option<String>, String, Version, u64);

#[derive(Default)]
pub struct TopicList {
    pub query: String,
    visible: Cached<Shown, Vec<Line>>,
    /// Topics and answers that show what is inside. The second window has its
    /// own.
    unfolded: BTreeSet<String>,
    /// Counts changes of `unfolded`.
    folds: u64,
    /// Bring the chosen topic into view.
    pub scroll: bool,
}

#[derive(Clone, PartialEq, Eq)]
enum Line {
    Head(&'static str),
    /// A topic and whether it is unfolded. None when it has no answers.
    Topic(Row, Option<bool>),
    /// An answer, a choice or a place it leads to.
    Inside(Row),
}

impl Line {
    fn row(&self) -> Option<&Row> {
        match self {
            Self::Head(_) => None,
            Self::Topic(row, _) | Self::Inside(row) => Some(row),
        }
    }

    /// The name of what is unfolded here, and whether it is.
    fn fold(&self) -> Option<(String, bool)> {
        match self {
            Self::Topic(row, open) => match &row.line {
                tree::Line::Topic(id) => Some((folded_topic(id), (*open)?)),
                _ => None,
            },
            Self::Inside(row) => match &row.line {
                tree::Line::Answer(id, _, open) => Some((id.clone(), (*open)?)),
                _ => None,
            },
            Self::Head(_) => None,
        }
    }
}

/// How the list remembers that a topic is unfolded. No answer has an ID like
/// this.
fn folded_topic(id: &str) -> String {
    format!("topic {id}")
}

impl TopicList {
    pub fn show_chosen(&mut self) {
        self.scroll = true;
        self.query.clear();
    }

    fn fold(&mut self, id: String, open: bool) {
        self.folds += u64::from(match open {
            true => self.unfolded.insert(id),
            false => self.unfolded.remove(&id),
        });
    }
}

enum Action {
    Choose(tree::Line),
    /// A place a choice leads to.
    Go(Target),
    Fold(String, bool),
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
        let version = self.version();
        let homes = self.answer_tree.homes(topics, version);
        let key = (
            query.clone(),
            self.person.clone(),
            language.clone(),
            version,
            self.topic_list.folds,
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
                    answers.any(|answer| person.could_say(Some(topic), answer))
                })
        };
        let unfolded = &self.topic_list.unfolded;
        self.topic_list.visible.get(key, || {
            let mut lines = Vec::new();
            for (kind, head) in [
                (Kind::Greeting, None),
                (Kind::Topic, Some("Topics")),
                (Kind::Call, Some("Calls")),
            ] {
                let found = topics.of(kind).filter(|(id, topic)| shown(id, topic));
                let mut found: Vec<_> = found
                    .map(|(id, topic)| (topic.name.shown(&language).to_lowercase(), id, topic))
                    .collect();
                found.sort_by(|a, b| (&a.0, a.1).cmp(&(&b.0, b.1)));
                if !found.is_empty() {
                    lines.extend(head.map(Line::Head));
                }
                for (_, id, topic) in found {
                    let open = unfolded.contains(&folded_topic(id));
                    let row = Row {
                        line: tree::Line::Topic(id.to_owned()),
                        depth: 0,
                        parent: None,
                    };
                    lines.push(Line::Topic(
                        row,
                        (!topic.answers.is_empty()).then_some(open),
                    ));
                    if !open {
                        continue;
                    }
                    let mut builder = Builder {
                        topics,
                        homes: &homes,
                        unfolded,
                        said: &|it| person.is_none_or(|person| person.could_say(Some(topic), it)),
                        rows: Vec::new(),
                    };
                    builder.topic(topic, 1);
                    lines.extend(builder.rows.into_iter().map(Line::Inside));
                }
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
        let active = shown.iter().position(|line| self.is_active_line(line));
        // A topic that is folded stands for whatever is active in it.
        let own = shown.iter().position(|line| {
            let topic = line.row().map(|row| &row.line);
            matches!(topic, Some(tree::Line::Topic(id)) if *id == self.topic)
        });
        let chosen = active.or(own);
        if std::mem::take(&mut self.topic_list.scroll)
            && let Some(row) = chosen
        {
            let top = row as f32 * step - ui.available_height() / 2.0;
            area = area.vertical_scroll_offset(top.max(0.0));
        }
        let mut action = None;
        area.show_rows(ui, height, shown.len(), |ui, rows| {
            for (at, line) in rows.clone().zip(&shown[rows]) {
                let row = match line {
                    Line::Head(text) => {
                        ui.horizontal(|ui| {
                            ui.set_height(height);
                            ui.add(Label::new(RichText::new(*text).small().weak()));
                        });
                        continue;
                    }
                    Line::Topic(row, _) | Line::Inside(row) => row,
                };
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    ui.add_space(row.depth as f32 * INDENT);
                    let (place, _) = ui.allocate_exact_size(vec2(18.0, height), Sense::hover());
                    if let Some((name, open)) = line.fold() {
                        let id = ui.id().with(("topics-fold", at));
                        let color = ui.visuals().weak_text_color();
                        if fold_sign(ui, place, id, open, color) {
                            action = Some(Action::Fold(name, !open));
                        }
                    }
                    let (mut text, color) = self.line_text(ui, topics, catalog, row);
                    if let tree::Line::Topic(id) = &row.line {
                        match worst.get(id.as_str()) {
                            Some(severity) if *severity != Severity::Translation => {
                                text = text.color(severity_color(ui, *severity));
                            }
                            _ => {}
                        }
                    } else if active != Some(at) {
                        text = text.color(color);
                    }
                    // Something at the right keeps the text at the left.
                    let button = Button::selectable(active == Some(at), text).right_text(());
                    let mut button = button.truncate();
                    if chosen == Some(at) && active.is_none() {
                        button = button.fill(ui.visuals().widgets.hovered.weak_bg_fill);
                    }
                    let size = vec2(ui.available_width(), height);
                    let response = ui.add(button.min_size(size));
                    if response.clicked() || response.secondary_clicked() {
                        action = Some(match &row.line {
                            tree::Line::Link(_, target) => Action::Go(target.clone()),
                            line => Action::Choose(line.clone()),
                        });
                    }
                    if response.double_clicked()
                        && let Some((name, open)) = line.fold()
                    {
                        action = Some(Action::Fold(name, !open));
                    }
                    if let tree::Line::Topic(id) = &row.line {
                        let response = response.on_hover_text(id);
                        response.context_menu(|ui| action = topic_menu(ui, id).or(action.take()));
                    }
                });
            }
        });
        if let Some(action) = action {
            self.topic_action(topics, action);
        }
    }

    fn is_active_line(&self, line: &Line) -> bool {
        let row = line.row();
        !self.on_entry && row.is_some_and(|row| self.is_active(row))
    }

    /// One line about a topic or something inside, and its color.
    fn line_text(
        &self,
        ui: &Ui,
        topics: &Topics,
        catalog: &Catalog,
        row: &Row,
    ) -> (RichText, Color32) {
        let names = self.names(topics, catalog);
        let plain = ui.visuals().text_color();
        let weak = ui.visuals().weak_text_color();
        let said = |text: &str| match text.trim() {
            "" => EMPTY.to_owned(),
            text => one_line(text),
        };
        let (text, color) = match &row.line {
            tree::Line::Topic(id) => (names.topic(id).to_owned(), plain),
            tree::Line::Answer(id, ..) => {
                let answer = topics.answer(id).map(|(_, answer)| answer);
                let text = answer.map_or("", |it| it.text.shown(&self.language));
                (said(text), plain)
            }
            tree::Line::Choice((answer, choice)) => {
                let answer = topics.answer(answer).map(|(_, answer)| answer);
                let choice = answer.and_then(|answer| answer.choice(choice));
                let text = choice.map_or("", |it| it.text.shown(&self.language));
                (format!("\"{}\"", said(text)), Part::Who.color(ui))
            }
            tree::Line::Link(_, target) => (format!("↪ {}", names.target(target)), weak),
            tree::Line::Head(text) => (text.clone(), weak),
            _ => (String::new(), weak),
        };
        (RichText::new(text), color)
    }

    fn topic_action(&mut self, topics: &mut Topics, action: Action) {
        self.focus = Focus::List;
        match action {
            Action::Choose(line) => self.select_line(topics, &line),
            Action::Go(target) => self.go_to_target(topics, &target),
            Action::Fold(name, open) => self.topic_list.fold(name, open),
            Action::Name(what) => self.start_naming(what),
            Action::Delete(id) => {
                self.turn_to_topic(&id);
                self.edit_all(topics, "Delete Topic", None, |topics| {
                    topics.remove_topic(&id);
                });
            }
        }
    }

    /// Keys for the topic itself.
    pub(crate) fn topic_keys(&mut self, ui: &Ui, topics: &mut Topics) {
        let pressed = |key| ui.input(|input| input.key_pressed(key));
        if pressed(Key::Insert) {
            self.start_naming(What::Topic(Kind::Topic));
        } else if self.topic != GREETING && pressed(Key::F2) {
            self.start_naming(What::Id(self.topic.clone()));
        } else if self.topic != GREETING && pressed(Key::Delete) {
            self.topic_action(topics, Action::Delete(self.topic.clone()));
        }
    }

    /// The arrows go over the list, and into what is inside.
    pub(crate) fn topic_list_keys(
        &mut self,
        ui: &Ui,
        step: i32,
        topics: &Topics,
        catalog: &Catalog,
    ) {
        let pressed = |key| ui.input(|input| input.key_pressed(key));
        let (left, right) = (pressed(Key::ArrowLeft), pressed(Key::ArrowRight));
        if ui.input(|input| input.modifiers.alt) || !left && !right && step == 0 {
            return;
        }
        let shown = self.visible_topics(topics, catalog);
        let active = shown.iter().find(|line| self.is_active_line(line));
        let fold = active.and_then(Line::fold);
        match fold {
            Some((name, false)) if right => self.topic_list.fold(name, true),
            Some((name, true)) if left => self.topic_list.fold(name, false),
            _ if right => self.focus = Focus::Tree,
            _ if left => {
                if let Some((answer, _)) = self.selection.choice() {
                    self.selection.only(&answer);
                } else {
                    self.turn_to_topic(&self.topic.clone());
                }
            }
            _ => {}
        }
        if step != 0 {
            if active.is_none() {
                // It is inside of a topic that is folded.
                self.turn_to_topic(&self.topic.clone());
            }
            let next = self.near(shown.iter().filter_map(Line::row), step);
            if let Some(line) = next {
                self.select_line(topics, line);
                self.topic_list.scroll = true;
            }
        }
    }
}

/// What can be done with a topic.
fn topic_menu(ui: &mut Ui, id: &str) -> Option<Action> {
    let mut action = None;
    let mut item = |enabled: bool, text: &str, value: Action| {
        if ui.add_enabled(enabled, Button::new(text)).clicked() {
            action = Some(value);
            ui.close();
        }
    };
    let free = id != GREETING;
    item(true, "New topic", Action::Name(What::Topic(Kind::Topic)));
    item(free, "Change ID", Action::Name(What::Id(id.to_owned())));
    item(free, "Delete", Action::Delete(id.to_owned()));
    action
}
