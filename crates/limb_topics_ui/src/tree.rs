//! A topic and its answers, from the one that is tried first to the last. An
//! answer unfolds into its choices and the replies to them.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use egui::{
    Align2, Button, Color32, Key, Modifiers, Rect, ScrollArea, Sense, Stroke, StrokeKind,
    TextFormat, TextStyle, Ui, pos2,
    text::{LayoutJob, TextWrapping},
    vec2,
};
use limb_topics::{Answer, Catalog, Keys, MoveTo, Target, Topic, Topics};

use crate::{
    Editor, Focus, Part, Section, Version,
    cache::Cached,
    describe::{EMPTY, Names, one_line, short},
    layout::Window,
    related::Related,
    text_field, warning_color,
};

/// The height of an answer: what is said, and a line about it.
pub const CARD: f32 = 40.0;
/// The height of everything else.
const LINE: f32 = 20.0;
const INDENT: f32 = 14.0;
const NUMBER: f32 = 24.0;

/// Selected answers by their IDs. The main one fills the fields. When there is
/// none, the topic itself is selected.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Selection {
    ids: BTreeSet<String>,
    main: Option<String>,
    /// A choice of the main one, which is meant instead of the whole answer.
    choice: Option<String>,
}

impl Selection {
    pub fn main(&self) -> Option<&str> {
        self.main.as_deref()
    }

    pub fn only(&mut self, id: &str) {
        self.ids = BTreeSet::from([id.to_owned()]);
        self.main = Some(id.to_owned());
        self.choice = None;
    }

    pub fn choice(&self) -> Option<Parent> {
        self.main.clone().zip(self.choice.clone())
    }

    pub fn leave_choice(&mut self) {
        self.choice = None;
    }

    /// The main one stays.
    pub fn add(&mut self, ids: impl IntoIterator<Item = String>) {
        self.ids.extend(ids);
    }

    fn toggle(&mut self, id: &str) {
        self.choice = None;
        if self.ids.remove(id) {
            if self.main() == Some(id) {
                self.main = self.ids.first().cloned();
            }
        } else {
            self.ids.insert(id.to_owned());
            self.main = Some(id.to_owned());
        }
    }

    pub fn contains(&self, id: &str) -> bool {
        self.ids.contains(id)
    }

    pub fn retain(&mut self, keep: impl Fn(&str) -> bool) {
        self.ids.retain(|id| keep(id));
        if self.main.as_ref().is_some_and(|id| !keep(id)) {
            self.main = self.ids.first().cloned();
        }
    }
}

/// A choice: the ID of its answer and its own.
pub type Parent = (String, String);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Line {
    /// An answer, its number in the list it belongs to and whether it is
    /// unfolded. None when it has nothing inside.
    Answer(String, usize, Option<bool>),
    Choice(Parent),
    /// A place that is shown elsewhere.
    Link(Parent, Target),
    Head(String),
    /// Heads that lead to their own lists. Above its answers a topic is the
    /// first of what can be selected.
    Topic(String),
    Quest(String),
    /// A journal entry by its key.
    Entry(String),
    /// Another dialogue of an NPC: a graph or other topics.
    File(String),
    /// Somebody, how many answers here are theirs, and whether these are
    /// shown.
    Person(String, usize, bool),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub line: Line,
    pub depth: usize,
    /// The choice it is under.
    pub parent: Option<Parent>,
}

type Shown = (String, Option<String>, Version, u64);

#[derive(Default)]
pub struct AnswerTree {
    rows: Cached<Shown, Vec<Row>>,
    homes: Cached<Version, BTreeMap<String, Parent>>,
    /// The topic whose answers were unfolded when it was chosen.
    entered: String,
    /// Answers that show their choices.
    unfolded: BTreeSet<String>,
    /// Counts changes of `unfolded`.
    folds: u64,
    /// Bring the selected answer into view.
    pub scroll: bool,
    /// The selected answers are being dragged to another place.
    dragging: bool,
    pub related: Cached<Related, Vec<Row>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Command {
    New,
    Copy,
    Delete,
    Move(MoveTo),
}

/// The choice every reply is shown under: the first one that leads to it.
fn homes(topics: &Topics) -> BTreeMap<String, Parent> {
    let mut homes = BTreeMap::new();
    let mut seen = BTreeSet::new();
    let answers: BTreeMap<&str, &Answer> = topics
        .answers()
        .map(|(_, answer)| (answer.id.as_str(), answer))
        .collect();
    let asked = answers.values().filter(|answer| !answer.reply);
    // Lost replies can have replies of their own.
    let all = asked.chain(answers.values().filter(|answer| answer.reply));
    for first in all {
        let mut open = vec![*first];
        while let Some(answer) = open.pop() {
            if !seen.insert(&answer.id) {
                continue;
            }
            for choice in &answer.choices {
                for target in &choice.to {
                    if let Target::Answer(id) = target
                        && let Some(next) = answers.get(id.as_str())
                        && next.reply
                        && next.id != first.id
                    {
                        let parent = (answer.id.clone(), choice.id.clone());
                        homes.entry(id.clone()).or_insert(parent);
                        open.push(next);
                    }
                }
            }
        }
    }
    homes
}

/// Puts the rows of the tree together.
pub struct Builder<'a> {
    pub topics: &'a Topics,
    pub homes: &'a BTreeMap<String, Parent>,
    pub unfolded: &'a BTreeSet<String>,
    pub said: &'a dyn Fn(&Answer) -> bool,
    pub rows: Vec<Row>,
}

impl Builder<'_> {
    /// Everything somebody can answer about a topic.
    pub fn topic(&mut self, topic: &Topic, depth: usize) {
        let (replies, asked): (Vec<&Answer>, Vec<&Answer>) =
            topic.answers.iter().partition(|answer| answer.reply);
        for (number, answer) in asked.into_iter().enumerate() {
            self.answer(answer, number, depth, None);
        }
        let lost = |answer: &&Answer| !self.homes.contains_key(&answer.id);
        let lost: Vec<&Answer> = replies.into_iter().filter(lost).collect();
        if !lost.is_empty() {
            self.head(Line::Head("No choice leads here".to_owned()), depth);
        }
        for (number, answer) in lost.into_iter().enumerate() {
            self.answer(answer, number, depth, None);
        }
    }

    pub fn head(&mut self, line: Line, depth: usize) {
        self.rows.push(Row {
            line,
            depth,
            parent: None,
        });
    }

    pub fn answer(
        &mut self,
        answer: &Answer,
        number: usize,
        depth: usize,
        parent: Option<&Parent>,
    ) {
        if !(self.said)(answer) {
            return;
        }
        let open = self.unfolded.contains(&answer.id);
        let open = (!answer.choices.is_empty()).then_some(open);
        self.rows.push(Row {
            line: Line::Answer(answer.id.clone(), number, open),
            depth,
            parent: parent.cloned(),
        });
        if open != Some(true) {
            return;
        }
        for choice in &answer.choices {
            let own = (answer.id.clone(), choice.id.clone());
            self.head(Line::Choice(own.clone()), depth + 1);
            for (number, target) in choice.to.iter().enumerate() {
                if let Target::Answer(id) = target
                    && self.homes.get(id) == Some(&own)
                    && let Some((_, reply)) = self.topics.answer(id)
                {
                    self.answer(reply, number, depth + 2, Some(&own));
                } else {
                    self.rows.push(Row {
                        line: Line::Link(own.clone(), target.clone()),
                        depth: depth + 2,
                        parent: Some(own.clone()),
                    });
                }
            }
        }
    }
}

impl AnswerTree {
    /// Whoever comes to a topic sees everything in it.
    pub fn enter(&mut self, id: &str, topics: &Topics) {
        if self.entered == id {
            return;
        }
        id.clone_into(&mut self.entered);
        let answers = topics.topic(id).into_iter().flat_map(|it| &it.answers);
        for answer in answers.filter(|answer| !answer.choices.is_empty()) {
            self.fold(&answer.id, true);
        }
    }

    /// Show or hide the choices of an answer. Returns whether that changed
    /// anything.
    pub fn fold(&mut self, id: &str, open: bool) -> bool {
        let changed = match open {
            true => self.unfolded.insert(id.to_owned()),
            false => self.unfolded.remove(id),
        };
        self.folds += u64::from(changed);
        changed
    }

    pub fn homes(&mut self, topics: &Topics, version: Version) -> Arc<BTreeMap<String, Parent>> {
        self.homes.get(version, || homes(topics))
    }

    /// What is unfolded, and a number that changes with it.
    pub fn unfolded(&self) -> (&BTreeSet<String>, u64) {
        (&self.unfolded, self.folds)
    }
}

impl Editor {
    /// The rows of the tree as they are unfolded now.
    pub(crate) fn rows(&mut self, topics: &Topics, catalog: &Catalog) -> Arc<Vec<Row>> {
        let version = self.version();
        let homes = self.answer_tree.homes(topics, version);
        let tree = &mut self.answer_tree;
        let key = (self.topic.clone(), self.person.clone(), version, tree.folds);
        let person = self.person.as_ref().and_then(|id| catalog.people.get(id));
        let topic = topics.topic(&self.topic);
        let unfolded = &tree.unfolded;
        tree.rows.get(key, || {
            let mut builder = Builder {
                topics,
                homes: &homes,
                unfolded,
                said: &|answer| person.is_none_or(|person| person.could_say(topic, answer)),
                rows: Vec::new(),
            };
            builder.head(Line::Topic(self.topic.clone()), 0);
            if let Some(topic) = topic {
                builder.topic(topic, 1);
            }
            builder.rows
        })
    }

    /// Unfold everything above an answer, so that the tree shows it.
    pub(crate) fn unfold_to(&mut self, topics: &Topics, id: &str) {
        let version = self.version();
        let homes = self.answer_tree.homes(topics, version);
        let mut at = id;
        let mut seen = BTreeSet::new();
        while let Some((answer, _)) = homes.get(at)
            && seen.insert(answer)
        {
            self.answer_tree.fold(answer, true);
            at = answer;
        }
        self.answer_tree.scroll = true;
    }

    /// The answer a branch begins with.
    pub(crate) fn head_of(&mut self, topics: &Topics, id: &str) -> String {
        let version = self.version();
        let homes = self.answer_tree.homes(topics, version);
        let mut at = id;
        let mut seen = BTreeSet::new();
        while let Some((answer, _)) = homes.get(at)
            && seen.insert(answer)
        {
            at = answer;
        }
        at.to_owned()
    }

    pub(crate) fn answers_ui(&mut self, ui: &mut Ui, topics: &mut Topics, catalog: &Catalog) {
        let rows = self.rows(topics, catalog);
        let mut command = None;
        self.commands_ui(ui, topics, &rows, &mut command);
        let mut act = Act::default();
        let salt = self.topic.clone();
        self.tree_ui(ui, topics, catalog, (&salt, &rows), &mut act);
        if self.person.is_some() && !rows.iter().any(|row| row.answer().is_some()) {
            ui.weak("This person has nothing to say here");
        }
        if let Some((id, open)) = act.fold {
            self.answer_tree.fold(&id, open);
        }
        if let Some((id, modifiers)) = act.clicked {
            self.click_answer(&rows, &id, modifiers);
        }
        if let Some(choice) = act.choice {
            self.focus = Focus::Tree;
            self.select_choice(choice);
        }
        if let Some(Line::Topic(id)) = act.opened {
            self.focus = Focus::Tree;
            self.turn_to_topic(&id);
        }
        if let Some(target) = act.target {
            self.go_to_target(topics, &target);
        }
        if let Some(command) = command.or(act.command) {
            self.focus = Focus::Tree;
            self.command(topics, command);
        }
    }

    fn commands_ui(
        &mut self,
        ui: &mut Ui,
        topics: &Topics,
        rows: &[Row],
        command: &mut Option<Command>,
    ) {
        let topic = topics.topic(&self.topic);
        let all = topic.map_or(0, |topic| topic.answers.len());
        ui.horizontal_wrapped(|ui| {
            let some = self.selection.main().is_some();
            let answer = some && self.selection.choice().is_none();
            let mut button = |text: &str, hint: &str, enabled: bool, value| {
                let button = ui.add_enabled(enabled, Button::new(text).small());
                if button.on_hover_text(hint).clicked() {
                    *command = Some(value);
                }
            };
            let hint = "Ins. It goes above the selected one, or under the selected choice";
            button("+ Answer", hint, true, Command::New);
            let hint = "Ctrl+D. It goes above the original";
            button("Copy", hint, answer, Command::Copy);
            let hint = "Del. Replies that nothing else leads to go as well";
            button("Delete", hint, some, Command::Delete);
            let (up, down) = (MoveTo::Up, MoveTo::Down);
            button("⬆", "Alt+Up. Alt+Home to the top", some, Command::Move(up));
            let hint = "Alt+Down. Alt+End to the bottom";
            button("⬇", hint, some, Command::Move(down));
            let shown = rows.iter().any(|row| row.depth > 1);
            let inside = topic.is_some_and(|it| it.answers.iter().any(|it| !it.choices.is_empty()));
            let (text, hint) = match shown {
                true => ("Fold", "Hide the choices of every answer"),
                false => ("Unfold", "Show the choices of every answer"),
            };
            let button = ui.add_enabled(inside, Button::new(text).small());
            if button.on_hover_text(hint).clicked() {
                let answers = topic.into_iter().flat_map(|topic| &topic.answers);
                for answer in answers.filter(|answer| !answer.choices.is_empty()) {
                    self.answer_tree.fold(&answer.id, !shown);
                }
            }
            ui.weak(all.to_string())
                .on_hover_text("The first one that fits is said, so special ones stand higher");
            // The graph shows it as well.
            let refusal = self
                .refusal
                .filter(|_| !self.windows.is_open(Window::Write));
            if let Some(refusal) = refusal {
                ui.colored_label(warning_color(ui), refusal);
            }
        });
    }

    /// Draw rows. Every list has its own name, and so its own place to scroll.
    pub(crate) fn tree_ui(
        &mut self,
        ui: &mut Ui,
        topics: &Topics,
        catalog: &Catalog,
        (salt, rows): (&str, &[Row]),
        act: &mut Act,
    ) {
        let gap = ui.spacing().item_spacing.y;
        let mut tops = Vec::with_capacity(rows.len() + 1);
        let mut y = 0.0;
        for row in rows {
            tops.push(y);
            y += row.height() + gap;
        }
        tops.push(y);
        let place = rows.iter().position(|row| self.is_active(row));
        let mut area = ScrollArea::vertical()
            .id_salt(("topics-tree", salt))
            .auto_shrink(false);
        if std::mem::take(&mut self.answer_tree.scroll)
            && let Some(place) = place
        {
            let top = tops[place] - (ui.available_height() - CARD) / 2.0;
            area = area.vertical_scroll_offset(top.max(0.0));
        }
        let names = self.names(topics, catalog);
        let parent = place.and_then(|place| rows[place].parent.clone());
        let mut dragging = self.answer_tree.dragging;
        area.show_viewport(ui, |ui, view| {
            ui.set_height(y);
            let origin = ui.max_rect().min;
            let width = ui.available_width();
            let first = tops.partition_point(|top| *top < view.top()).max(1) - 1;
            for (at, row) in rows.iter().enumerate().skip(first) {
                if tops[at] > view.bottom() {
                    break;
                }
                let indent = row.depth as f32 * INDENT;
                let min = origin + vec2(indent, tops[at]);
                let rect = Rect::from_min_size(min, vec2(width - indent, row.height()));
                // An answer can be in the list more than once.
                let id = ui.id().with(("topics-row", at));
                self.row_ui(ui, (id, rect), row, &names, act, &mut dragging);
            }
            let pointer = ui.input(|input| input.pointer.interact_pos());
            if let Some(pointer) = pointer.filter(|_| dragging) {
                // Only the list the answer is in has places for it.
                let same = |row: &Row| row.parent == parent && row.number().is_some();
                let near = rows.iter().enumerate().filter(|(_, row)| same(row));
                let mut places: Vec<(usize, f32)> = near
                    .clone()
                    .filter_map(|(at, row)| Some((row.number()?, tops[at])))
                    .collect();
                if let Some((last, row)) = near.clone().next_back() {
                    let after = rows[last + 1..].iter().position(|it| it.depth <= row.depth);
                    let end = after.map_or(rows.len(), |more| last + 1 + more);
                    places.push((row.number().unwrap_or_default() + 1, tops[end]));
                }
                let far = |(_, top): &(usize, f32)| (origin.y + top - pointer.y).abs();
                let best = places.iter().min_by(|a, b| far(a).total_cmp(&far(b)));
                if let Some((number, top)) = best {
                    let line = Stroke::new(2.0, ui.visuals().hyperlink_color);
                    let y = origin.y + top - gap / 2.0;
                    ui.painter().hline(ui.max_rect().x_range(), y, line);
                    if ui.input(|input| input.pointer.any_released()) {
                        act.command = Some(Command::Move(MoveTo::Before(*number)));
                    }
                }
            }
        });
        self.answer_tree.dragging = dragging && ui.input(|input| input.pointer.any_down());
    }

    fn row_ui(
        &self,
        ui: &mut Ui,
        (id, rect): (egui::Id, Rect),
        row: &Row,
        names: &Names<'_>,
        act: &mut Act,
        dragging: &mut bool,
    ) {
        let small = TextStyle::Small.resolve(ui.style());
        let weak = ui.visuals().weak_text_color();
        match &row.line {
            Line::Head(text) => {
                let place = rect.left_center();
                ui.painter()
                    .text(place, Align2::LEFT_CENTER, text, small, weak);
            }
            Line::Choice(parent) => {
                let (answer, choice) = parent;
                let response = ui.interact(rect, id, Sense::click());
                let selected = self.is_active(row);
                if selected || response.hovered() {
                    back(ui, rect, selected, response.hovered());
                }
                let found = names.topics.answer(answer);
                let choice = found.and_then(|(_, answer)| answer.choice(choice));
                let text = choice.map_or("", |choice| choice.text.shown(names.language));
                let text = match text.trim() {
                    "" => EMPTY.to_owned(),
                    text => format!("\"{}\"", one_line(text)),
                };
                let color = match selected {
                    true => ui.visuals().selection.stroke.color,
                    false => Part::Who.color(ui),
                };
                line(
                    ui,
                    rect.shrink2(vec2(4.0, 2.0)),
                    vec![(text, color)],
                    TextStyle::Body,
                );
                if response.clicked() {
                    act.choice = Some(parent.clone());
                }
            }
            Line::Link(_, target) => {
                let response = ui.interact(rect, id, Sense::click());
                let color = match response.hovered() {
                    true => ui.visuals().hyperlink_color,
                    false => weak,
                };
                let text = format!("↪ {}", names.target(target));
                line(
                    ui,
                    rect.shrink2(vec2(4.0, 2.0)),
                    vec![(text, color)],
                    TextStyle::Body,
                );
                if response.on_hover_text("Go there").clicked() {
                    act.target = Some(target.clone());
                }
            }
            Line::Topic(topic) if !self.is_related() => {
                let response = ui.interact(rect, id, Sense::click());
                let selected = self.is_active(row);
                back(ui, rect, selected, response.hovered());
                let color = match selected {
                    true => ui.visuals().selection.stroke.color,
                    false => ui.visuals().strong_text_color(),
                };
                let text = vec![(names.topic(topic).to_owned(), color)];
                line(ui, rect.shrink2(vec2(6.0, 4.0)), text, TextStyle::Body);
                if response.on_hover_text(topic).clicked() {
                    act.opened = Some(row.line.clone());
                }
            }
            Line::Topic(_) | Line::Quest(_) => {
                let response = ui.interact(rect, id, Sense::click());
                let color = match response.hovered() {
                    true => ui.visuals().hyperlink_color,
                    false => ui.visuals().strong_text_color(),
                };
                let text = match &row.line {
                    Line::Quest(id) => names.quest(id).to_owned(),
                    Line::Topic(id) => names.topic(id).to_owned(),
                    _ => return,
                };
                let place = rect.with_min_y(rect.top() + 6.0);
                let place = place.with_min_x(rect.left() + 4.0);
                line(ui, place, vec![(text, color)], TextStyle::Body);
                if response
                    .on_hover_text("Open it in the first list")
                    .clicked()
                {
                    act.opened = Some(row.line.clone());
                }
            }
            Line::File(path) => {
                let response = ui.interact(rect, id, Sense::click());
                back(ui, rect, false, response.hovered());
                let place = rect.shrink2(vec2(6.0, 2.0));
                let color = ui.visuals().hyperlink_color;
                line(ui, place, vec![(path.clone(), color)], TextStyle::Body);
                if response.on_hover_text("Open this dialogue").clicked() {
                    act.opened = Some(row.line.clone());
                }
            }
            Line::Entry(key) => {
                let response = ui.interact(rect, id, Sense::click());
                let selected = self.on_entry && self.entry.as_ref() == Some(key);
                back(ui, rect, selected, response.hovered());
                let text = match names.entry(key).trim() {
                    "" => EMPTY.to_owned(),
                    text => one_line(text),
                };
                let color = match selected {
                    true => ui.visuals().selection.stroke.color,
                    false => Part::Then.color(ui),
                };
                let place = rect.shrink2(vec2(6.0, 2.0));
                line(ui, place, vec![(text, color)], TextStyle::Body);
                if response.clicked() {
                    act.opened = Some(row.line.clone());
                }
            }
            Line::Person(person, count, open) => {
                let response = ui.interact(rect, id, Sense::click());
                back(ui, rect, false, response.hovered());
                let sign = Rect::from_min_size(rect.min, vec2(NUMBER - 4.0, rect.height()));
                if fold_sign(ui, sign, id.with("fold"), *open, weak) {
                    act.fold = Some((folded_person(person), !open));
                }
                let name = names.catalog.person_name(names.language, person);
                let is_same = |it: &str| it.eq_ignore_ascii_case(person);
                let id = if is_same(name) { "" } else { person };
                let parts = vec![
                    (name.to_owned(), Part::Who.color(ui)),
                    (format!("  {count}  {id}"), weak),
                ];
                let place = rect.shrink2(vec2(0.0, 2.0));
                let place = place.with_min_x(rect.left() + NUMBER);
                line(ui, place, parts, TextStyle::Body);
                let hint = "Open this NPC in the first list";
                if response.on_hover_text(hint).clicked() {
                    act.opened = Some(row.line.clone());
                }
            }
            Line::Answer(answer, _, open) => {
                let Some((_, found)) = names.topics.answer(answer) else {
                    return;
                };
                let related = self.is_related();
                let sense = match related {
                    true => Sense::click(),
                    false => Sense::click_and_drag(),
                };
                let response = ui.interact(rect, id, sense);
                let instead = related && self.on_entry || self.selection.choice.is_some();
                let selected = self.selection.contains(answer) && !instead;
                back(ui, rect, selected, response.hovered());
                let number = pos2(rect.left() + NUMBER - 6.0, rect.top() + 4.0);
                let count = (row.number().unwrap_or_default() + 1).to_string();
                let color = match selected {
                    true => ui.visuals().selection.stroke.color,
                    false => weak,
                };
                ui.painter()
                    .text(number, Align2::RIGHT_TOP, count, small, color);
                let text = rect.with_min_x(rect.left() + NUMBER);
                card(ui, text, found, names, selected);
                if let Some(open) = open {
                    let sign = Rect::from_min_size(
                        rect.min + vec2(4.0, 20.0),
                        vec2(NUMBER - 6.0, rect.height() - 20.0),
                    );
                    if fold_sign(ui, sign, id.with("fold"), *open, color) {
                        act.fold = Some((answer.clone(), !open));
                    }
                }
                let modifiers = ui.input(|input| input.modifiers);
                if response.clicked() {
                    act.clicked = Some((answer.clone(), modifiers));
                }
                if response.double_clicked() && open.is_some() {
                    act.fold = Some((answer.clone(), *open == Some(false)));
                }
                if (response.secondary_clicked() || response.drag_started()) && !selected {
                    act.clicked = Some((answer.clone(), Modifiers::NONE));
                }
                *dragging |= response.drag_started();
                response.context_menu(|ui| {
                    if related {
                        if ui.button("Show it in its topic").clicked() {
                            act.target = Some(Target::Answer(answer.clone()));
                            ui.close();
                        }
                        return;
                    }
                    let mut item = |text: &str, keys: &str, value| {
                        if ui.add(Button::new(text).shortcut_text(keys)).clicked() {
                            act.command = Some(value);
                            ui.close();
                        }
                    };
                    item("New answer above", "Ins", Command::New);
                    item("Copy", "Ctrl+D", Command::Copy);
                    item("Delete", "Del", Command::Delete);
                    item("Move to the top", "Alt+Home", Command::Move(MoveTo::First));
                    item("Move to the bottom", "Alt+End", Command::Move(MoveTo::Last));
                });
            }
        }
    }

    /// Whether this row is what the fields show.
    pub(crate) fn is_active(&self, row: &Row) -> bool {
        match &row.line {
            Line::Topic(id) => self.on_topic() && self.topic == *id,
            Line::Choice(parent) => self.selection.choice().as_ref() == Some(parent),
            Line::Answer(id, ..) => {
                self.selection.main() == Some(id) && self.selection.choice.is_none()
            }
            _ => false,
        }
    }

    /// Select a choice, and with it the answer it belongs to.
    pub(crate) fn select_choice(&mut self, (answer, choice): Parent) {
        self.selection.only(&answer);
        self.selection.choice = Some(choice);
        self.show_choice = true;
        self.refusal = None;
    }

    pub(crate) fn click_answer(&mut self, rows: &[Row], id: &str, modifiers: Modifiers) {
        self.focus = Focus::Tree;
        self.refusal = None;
        let shown: Vec<&str> = rows.iter().filter_map(Row::answer).collect();
        let place = |id: &str| shown.iter().position(|it| *it == id);
        let main = self.selection.main().and_then(place);
        match main.zip(place(id)) {
            Some((from, to)) if modifiers.shift => {
                let picked = &shown[from.min(to)..=from.max(to)];
                let picked = picked.iter().map(|id| (*id).to_owned());
                self.selection.add(picked);
            }
            _ if modifiers.command => self.selection.toggle(id),
            _ => self.selection.only(id),
        }
    }

    pub(crate) fn go_to_target(&mut self, topics: &Topics, target: &Target) {
        let place = match target {
            Target::Topic(id) => limb_topics::Place {
                topic: Some(id.clone()),
                ..Default::default()
            },
            Target::Answer(id) => limb_topics::Place {
                topic: topics.answer(id).map(|(topic, _)| topic.to_owned()),
                answer: Some(id.clone()),
                ..Default::default()
            },
        };
        self.go_to(topics, &place);
    }

    fn command(&mut self, topics: &mut Topics, command: Command) {
        // Between answers that are hidden a place is a guess.
        if self.person.is_some() && command != Command::Delete {
            self.refusal = Some("Look as everybody to add or move answers");
            return;
        }
        let version = self.version();
        let homes = self.answer_tree.homes(topics, version);
        let main = self.selection.main().map(str::to_owned);
        let parent = main.as_ref().and_then(|main| homes.get(main).cloned());
        if let Some((answer, choice)) = self.selection.choice() {
            match command {
                Command::New => {
                    let reply = Answer::default();
                    let parent = Some((answer, choice));
                    let added = self.insert(topics, "New Answer", None, parent, reply);
                    self.write(topics, added);
                }
                Command::Copy => {}
                Command::Delete => self.edit_all(topics, "Remove Choice", None, |topics| {
                    topics.remove_choice(&answer, &choice);
                }),
                Command::Move(to) => self.edit_all(topics, "Move Choice", None, |topics| {
                    topics.move_choice(&answer, &choice, to);
                }),
            }
            self.answer_tree.scroll = true;
            return;
        }
        match command {
            Command::New => {
                let added = self.insert(topics, "New Answer", main, parent, Answer::default());
                self.write(topics, added);
            }
            Command::Copy => {
                if let Some(answer) = self.answer(topics).cloned() {
                    let added = self.insert(topics, "Copy Answer", main, parent, answer);
                    self.select(topics, added);
                }
            }
            Command::Delete => {
                let ids = self.selection.ids.clone();
                let near = main.and_then(|main| neighbour(topics, &parent, &main, &ids));
                self.edit_all(topics, "Delete Answer", None, |topics| {
                    topics.remove_answers(&ids);
                });
                self.select(topics, near);
            }
            Command::Move(to) => {
                let topic = self.topic.clone();
                let ids = self.selection.ids.clone();
                self.edit_all(topics, "Move Answer", None, |topics| match &parent {
                    None => topics.move_answers(&topic, &ids, to),
                    Some((answer, choice)) => {
                        let chosen: Vec<Target> = ids.into_iter().map(Target::Answer).collect();
                        topics.move_targets(answer, choice, &chosen, to);
                    }
                });
            }
        }
        self.answer_tree.scroll = true;
    }

    /// Add an answer to the topic that is selected.
    pub(crate) fn add_answer(&mut self, topics: &mut Topics) {
        self.command(topics, Command::New);
    }

    /// Select an answer that was just added. Its text can be typed at once.
    fn write(&mut self, topics: &Topics, added: Option<String>) {
        let field = added.as_ref().map(|id| text_field(id, &self.language));
        self.new_field = field;
        self.select(topics, added);
    }

    /// Put an answer above another one, into the same list.
    fn insert(
        &mut self,
        topics: &mut Topics,
        label: &'static str,
        before: Option<String>,
        parent: Option<Parent>,
        mut answer: Answer,
    ) -> Option<String> {
        let topic = self.topic.clone();
        answer.reply = parent.is_some();
        self.edit_all(topics, label, None, |topics| {
            let answers = &topics.topic(&topic)?.answers;
            let at = answers
                .iter()
                .position(|it| Some(&it.id) == before.as_ref());
            let id = topics.insert_answer(&topic, at, answer)?;
            if let Some((answer, choice)) = parent {
                let target = Target::Answer(id.clone());
                let before = before.map(Target::Answer);
                topics.edit_answer(&answer, |answer| {
                    let choices = answer.choices.iter_mut().filter(|it| it.id == choice);
                    for choice in choices {
                        let at = choice.to.iter().position(|it| Some(it) == before.as_ref());
                        choice
                            .to
                            .insert(at.unwrap_or(choice.to.len()), target.clone());
                    }
                });
            }
            Some(id)
        })
    }

    /// Choose an answer and show it, wherever the tree has it.
    pub(crate) fn select(&mut self, topics: &Topics, answer: Option<String>) {
        if let Some(id) = answer {
            self.selection.only(&id);
            self.unfold_to(topics, &id);
        }
    }

    /// Keys work while no field is edited.
    pub(crate) fn keys(&mut self, ui: &Ui, topics: &mut Topics, catalog: &Catalog, keys: &Keys) {
        let ctx = ui.ctx();
        let away = ctx.egui_wants_keyboard_input() || egui::Popup::is_any_open(ctx);
        if away {
            return;
        }
        let modifiers = ui.input(|input| input.modifiers);
        let pressed = |key| ui.input(|input| input.key_pressed(key));
        let step = i32::from(pressed(Key::ArrowDown)) - i32::from(pressed(Key::ArrowUp));
        match self.section {
            Section::Dialogue if self.focus == Focus::List => {
                self.topic_list_keys(ui, step, topics, catalog);
                if self.on_topic() {
                    return self.topic_keys(ui, topics);
                }
            }
            Section::People if self.focus == Focus::List => {
                return self.people_keys(step, topics, catalog);
            }
            _ if self.is_related() => return self.related_keys(step, topics, catalog),
            Section::Journal => return self.entry_keys(ui, topics, keys),
            _ => {}
        }
        let command = if pressed(Key::Insert) {
            Some(Command::New)
        } else if pressed(Key::Delete) {
            Some(Command::Delete)
        } else if modifiers.command && pressed(Key::D) {
            Some(Command::Copy)
        } else if modifiers.alt {
            let moves = [
                (Key::ArrowUp, MoveTo::Up),
                (Key::ArrowDown, MoveTo::Down),
                (Key::Home, MoveTo::First),
                (Key::End, MoveTo::Last),
            ];
            let found = moves.into_iter().find(|(key, _)| pressed(*key));
            found.map(|(_, to)| Command::Move(to))
        } else {
            None
        };
        let some = self.selection.main().is_some();
        if let Some(command) = command.filter(|it| matches!(it, Command::New) || some) {
            self.command(topics, command);
        }
        if modifiers.alt || self.focus == Focus::List {
            return;
        }
        if pressed(Key::ArrowRight) {
            if let Some(main) = self.selection.main().map(str::to_owned) {
                self.answer_tree.fold(&main, true);
            }
        } else if pressed(Key::ArrowLeft) {
            let main = self.selection.main().map(str::to_owned);
            match (main, self.selection.choice()) {
                (Some(answer), Some(_)) => self.selection.only(&answer),
                (Some(answer), None) if self.answer_tree.fold(&answer, false) => {}
                // There is nothing to fold, so the list is next.
                _ => self.focus = Focus::List,
            }
        }
        if step != 0 {
            let rows = self.rows(topics, catalog);
            if let Some(line) = self.near(rows.iter(), step) {
                self.select_line(topics, line);
                self.answer_tree.scroll = true;
            }
        }
    }

    /// The next row above or below that can be selected.
    pub(crate) fn near<'r>(
        &self,
        rows: impl Iterator<Item = &'r Row>,
        step: i32,
    ) -> Option<&'r Line> {
        let rows = rows.filter(|row| {
            let line = &row.line;
            matches!(line, Line::Topic(_) | Line::Choice(_) | Line::Answer(..))
        });
        let rows: Vec<&Row> = rows.collect();
        let at = rows.iter().position(|row| self.is_active(row));
        let next = at.map_or(0, |at| at.saturating_add_signed(step as isize));
        rows.get(next).map(|row| &row.line)
    }

    /// Fill the fields with a topic, an answer or a choice.
    pub(crate) fn select_line(&mut self, topics: &Topics, line: &Line) {
        match line {
            Line::Topic(id) => self.turn_to_topic(id),
            Line::Answer(answer, ..) | Line::Choice((answer, _)) => {
                if let Some((topic, _)) = topics.answer(answer) {
                    self.choose_topic(topic);
                    self.on_entry = false;
                    self.refusal = None;
                    self.select(topics, Some(answer.clone()));
                }
                if let Line::Choice(choice) = line {
                    self.select_choice(choice.clone());
                }
            }
            _ => {}
        }
    }
}

/// What the user did in the tree.
#[derive(Default)]
pub struct Act {
    command: Option<Command>,
    pub clicked: Option<(String, Modifiers)>,
    pub choice: Option<Parent>,
    pub fold: Option<(String, bool)>,
    pub target: Option<Target>,
    /// A head, an entry or a person that was clicked.
    pub opened: Option<Line>,
}

/// How the tree remembers that the answers of a person are shown. No answer
/// has an ID like this.
pub fn folded_person(id: &str) -> String {
    format!("person {id}")
}

fn back(ui: &Ui, rect: Rect, selected: bool, hovered: bool) {
    let visuals = ui.visuals();
    let color = if selected {
        visuals.selection.bg_fill
    } else if hovered {
        visuals.widgets.hovered.weak_bg_fill
    } else {
        visuals.faint_bg_color
    };
    ui.painter().rect_filled(rect, 3.0, color);
}

impl Row {
    fn height(&self) -> f32 {
        match self.line {
            Line::Answer(..) => CARD,
            Line::Topic(_) | Line::Quest(_) => LINE + 6.0,
            Line::Entry(_) | Line::File(_) | Line::Person(..) => LINE + 2.0,
            _ => LINE,
        }
    }

    pub fn answer(&self) -> Option<&str> {
        match &self.line {
            Line::Answer(id, ..) => Some(id),
            _ => None,
        }
    }

    fn number(&self) -> Option<usize> {
        match &self.line {
            Line::Answer(_, number, _) => Some(*number),
            _ => None,
        }
    }
}

/// The answer to choose when some of a list are gone.
fn neighbour(
    topics: &Topics,
    parent: &Option<Parent>,
    main: &str,
    gone: &BTreeSet<String>,
) -> Option<String> {
    let list: Vec<&str> = match parent {
        Some((answer, choice)) => {
            let (_, answer) = topics.answer(answer)?;
            let targets = answer.choice(choice)?.to.iter();
            let answers = targets.filter_map(|target| match target {
                Target::Answer(id) => Some(id.as_str()),
                Target::Topic(_) => None,
            });
            answers.collect()
        }
        None => {
            let topic = topics.topic(topics.answer(main)?.0)?;
            let asked = topic.answers.iter().filter(|answer| !answer.reply);
            asked.map(|answer| answer.id.as_str()).collect()
        }
    };
    let at = list.iter().position(|id| *id == main)?;
    let left = |id: &&&str| !gone.contains(**id);
    let below = list[at..].iter().find(left);
    let near = below.or_else(|| list[..at].iter().rev().find(left));
    // The last reply is gone, so its question is next.
    near.map(|id| (*id).to_owned())
        .or_else(|| Some(parent.as_ref()?.0.clone()))
}

/// A box with a plus or a minus, as folders have it.
pub fn fold_sign(ui: &Ui, rect: Rect, id: egui::Id, open: bool, color: Color32) -> bool {
    let response = ui.interact(rect, id, Sense::click());
    response.widget_info(|| {
        let name = if open { "Fold" } else { "Unfold" };
        egui::WidgetInfo::labeled(egui::WidgetType::Button, true, name)
    });
    let color = match response.hovered() {
        true => ui.visuals().strong_text_color(),
        false => color,
    };
    let center = rect.center().round();
    let line = Stroke::new(1.0, color);
    let paint = ui.painter();
    let sign = Rect::from_center_size(center, vec2(11.0, 11.0));
    paint.rect_stroke(sign, 1.0, line, StrokeKind::Middle);
    paint.hline(center.x - 3.0..=center.x + 3.0, center.y, line);
    if !open {
        paint.vline(center.x, center.y - 3.0..=center.y + 3.0, line);
    }
    response.clicked()
}

/// Colored parts in one line that is cut at the end.
fn line(ui: &Ui, rect: Rect, parts: Vec<(String, Color32)>, style: TextStyle) {
    let font = style.resolve(ui.style());
    let paint = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    let mut job = LayoutJob {
        wrap: TextWrapping::truncate_at_width(rect.width()),
        ..LayoutJob::default()
    };
    for (text, color) in parts {
        job.append(&text, 0.0, TextFormat::simple(font.clone(), color));
    }
    let galley = paint.layout_job(job);
    paint.galley(rect.min, galley, ui.visuals().text_color());
}

/// An answer in two lines: what is said, and who says it, when, and what then.
pub fn card(ui: &Ui, rect: Rect, answer: &Answer, names: &Names<'_>, selected: bool) {
    let visuals = ui.visuals();
    let (text, weak) = if selected {
        let color = visuals.selection.stroke.color;
        (color, color)
    } else {
        (visuals.text_color(), visuals.weak_text_color())
    };
    let said = answer.text.shown(names.language);
    let first = if said.trim().is_empty() {
        (EMPTY.to_owned(), weak)
    } else {
        (one_line(said), text)
    };
    let rect = rect.with_max_x(rect.right() - 6.0);
    let top = Rect::from_min_size(rect.min + vec2(0.0, 3.0), vec2(rect.width(), 18.0));
    line(ui, top, vec![first], TextStyle::Body);
    let mut second = Vec::new();
    for (part, summary) in names.summary(answer) {
        if !second.is_empty() {
            second.push(("  ·  ".to_owned(), weak));
        }
        let color = if selected { text } else { part.color(ui) };
        second.push((summary, color));
    }
    let mut conditions = answer.conditions.iter();
    if !conditions.any(|it| names.condition(it).0 == Part::Who) {
        let gap = if second.is_empty() { "" } else { "  ·  " };
        second.insert(0, (format!("anybody{gap}"), weak));
    }
    let bottom = Rect::from_min_size(rect.min + vec2(0.0, 22.0), vec2(rect.width(), 16.0));
    line(ui, bottom, second, TextStyle::Small);
}

impl Names<'_> {
    /// A place a choice leads to.
    pub fn target(&self, target: &Target) -> String {
        match target {
            Target::Topic(id) => format!("topic {}", self.topic(id)),
            Target::Answer(id) => match self.topics.answer(id) {
                Some((_, answer)) if answer.text.is_empty() => "an answer without text".to_owned(),
                Some((_, answer)) => short(answer.text.shown(self.language)),
                None => format!("{id}, which is gone"),
            },
        }
    }
}
