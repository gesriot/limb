//! Who says an answer and when: rows of fields over the expressions of the
//! engine.

use std::collections::BTreeMap;

use egui::{
    Align, Button, ComboBox, DragValue, Layout, RichText, ScrollArea, TextEdit, TextStyle, Ui, vec2,
};
use limb_gameplay::{Expr, Fact};
use limb_topics::{
    Answer, Assign, Catalog, Compare, EffectRow, OneOf, Row, Subject, Target, Topics, slug,
};

use crate::{
    Editor, Part,
    describe::{EMPTY, Names, cut, sign},
    error_color,
    fields::label,
    layout::{Window, fold_button},
    pick::{Choice, Pick, Several, Tick, Ticked, menu_list},
};

/// A name in the menu, what it makes and a hint.
type Kind = (&'static str, fn(String) -> Subject, &'static str);

/// What a row can look at.
const SUBJECTS: [Kind; 6] = [
    ("Fact", Subject::Fact, "Something about the world"),
    ("Memory", Subject::Memory, "What this speaker remembers"),
    (
        "Heard",
        Subject::Visits,
        "How many times this speaker has said an answer",
    ),
    ("Has item", Subject::Item, "How many of it the player has"),
    ("Wears", Subject::Equipped, "Whether the player wears it"),
    ("Speaker", Subject::Speaker, "A property of the speaker"),
];

fn kind(subject: &Subject) -> &'static str {
    match subject {
        Subject::Fact(_) => "Fact",
        Subject::Memory(_) => "Memory",
        Subject::Visits(_) => "Heard",
        Subject::Item(_) => "Has item",
        Subject::Equipped(_) => "Wears",
        Subject::Speaker(_) => "Speaker",
    }
}

/// Names a subject of this kind can have, each with a note.
pub fn subject_names(names: &Names<'_>, subject: &Subject) -> Vec<(String, String)> {
    let catalog = names.catalog;
    let plain = |name: &str| (name.to_owned(), String::new());
    match subject {
        Subject::Fact(_) => catalog.fact_names().map(plain).collect(),
        Subject::Memory(_) => catalog.facts.speaker.keys().map(|it| plain(it)).collect(),
        Subject::Speaker(_) => {
            let all = catalog.speakers(names.topics).into_keys();
            all.map(|name| plain(&name)).collect()
        }
        Subject::Item(_) | Subject::Equipped(_) => catalog
            .items
            .iter()
            .map(|(id, _)| (id.to_owned(), names.item(id).to_owned()))
            .collect(),
        Subject::Visits(_) => names
            .topics
            .answers()
            .map(|(_, answer)| (answer.id.clone(), names.answer(&answer.id)))
            .collect(),
    }
}

/// An example of a value, which tells the type.
fn example(names: &Names<'_>, subject: &Subject) -> Option<Fact> {
    let catalog = names.catalog;
    match subject {
        Subject::Fact(name) => catalog.fact(name),
        Subject::Memory(name) => catalog.facts.speaker.get(name).cloned(),
        Subject::Speaker(name) => {
            let mut all = catalog.speakers(names.topics);
            all.remove(name)
                .and_then(|values| values.into_iter().next())
        }
        Subject::Visits(_) | Subject::Item(_) => Some(Fact::Number(1.0)),
        Subject::Equipped(_) => Some(Fact::Bool(true)),
    }
}

/// A row about something, before the user says what exactly.
fn fresh(names: &Names<'_>, subject: Subject) -> Row {
    let value = example(names, &subject).unwrap_or(Fact::Bool(true));
    let compare = match value {
        Fact::Number(_) => Compare::AtLeast,
        Fact::Bool(_) | Fact::String(_) => Compare::Equal,
    };
    let value = match value {
        Fact::Bool(_) => Fact::Bool(true),
        value => value,
    };
    Row {
        subject,
        compare,
        value,
    }
}

/// Fields for a value.
pub fn value_ui(ui: &mut Ui, salt: &str, names: &Names<'_>, value: &mut Fact) -> bool {
    match value {
        Fact::Bool(value) => {
            let before = *value;
            ComboBox::from_id_salt(salt)
                .width(56.0)
                .selected_text(if *value { "yes" } else { "no" })
                .show_ui(ui, |ui| {
                    ui.selectable_value(value, true, "yes");
                    ui.selectable_value(value, false, "no");
                });
            *value != before
        }
        Fact::Number(value) => {
            // Whole numbers are the usual case, but "0.5" can be typed.
            let field = DragValue::new(value).custom_formatter(|value, _| value.to_string());
            ui.add(field).changed()
        }
        Fact::String(value) => {
            let shown = names.value(&Fact::String(value.clone()));
            let known = [(value.clone(), shown)];
            let picked = Pick {
                salt,
                current: Some(value),
                blank: None,
                width: 150.0,
                free: true,
            }
            .show(ui, choices(&known));
            match picked.flatten() {
                Some(text) => {
                    *value = text;
                    true
                }
                None => false,
            }
        }
    }
}

/// Lines for a list. A note that only repeats the ID is left out.
pub fn choices<'a, S: AsRef<str>>(names: &'a [(S, String)]) -> impl Iterator<Item = Choice<'a>> {
    names.iter().map(|(id, note)| Choice {
        id: id.as_ref(),
        note: if note == id.as_ref() { "" } else { note },
    })
}

/// Properties with a field of their own: the first plain condition about
/// each. The rest are rows like any other.
fn fields(conditions: &[String]) -> BTreeMap<String, (usize, OneOf)> {
    let mut fields = BTreeMap::new();
    for (at, source) in conditions.iter().enumerate() {
        if let Some(one) = OneOf::parse(source)
            && let Subject::Speaker(name) = &one.subject
            && !name.is_empty()
        {
            fields.entry(name.clone()).or_insert((at, one));
        }
    }
    fields
}

/// Values a subject usually has.
fn known_values(names: &Names<'_>, subject: &Subject) -> Vec<Fact> {
    if let Subject::Speaker(name) = subject {
        let mut all = names.catalog.speakers(names.topics);
        return all.remove(name).unwrap_or_default();
    }
    let mut known: Vec<Fact> = example(names, subject).into_iter().collect();
    let mut add = |value: Fact| {
        if !known.contains(&value) {
            known.push(value);
        }
    };
    let topics = names.topics.topics();
    let whole = topics.flat_map(|(_, topic)| &topic.conditions);
    let answers = names.topics.answers();
    let conditions = whole.chain(answers.flat_map(|(_, answer)| &answer.conditions));
    for one in conditions.filter_map(|it| OneOf::parse(it)) {
        if one.subject == *subject {
            one.values.into_iter().for_each(&mut add);
        }
    }
    for (_, answer) in names.topics.answers() {
        for row in answer.effects.iter().filter_map(|it| EffectRow::parse(it)) {
            if let EffectRow::Assign(other, Assign::Set, value) = row
                && other == *subject
            {
                add(value);
            }
        }
    }
    known
}

/// What happened to a condition.
enum Change {
    /// The new source, and whether the user is still typing it.
    Source(String, bool),
    /// Another value of a property was typed. The file declares it.
    Declare(String, String, Option<String>),
    Remove,
}

impl Editor {
    pub(crate) fn conditions_ui(&mut self, ui: &mut Ui, topics: &mut Topics, catalog: &Catalog) {
        ui.horizontal(|ui| {
            let color = Part::When.color(ui);
            ui.label(RichText::new("Conditions").strong().color(color));
            let written = !self.on_entry || self.has_writer(topics);
            if written && self.conditions(topics).is_some() {
                self.add_condition_ui(ui, topics, catalog);
            }
            ui.weak(if self.on_entry {
                "of the answer that writes the entry"
            } else if self.on_topic() {
                "of the whole topic, before any answer is looked for"
            } else {
                "All of them have to hold"
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if fold_button(ui, "⏷") {
                    self.windows.set(Window::Conditions, false);
                }
            });
        });
        if self.on_entry && !self.has_writer(topics) {
            ui.weak("No answer writes this entry yet, so nothing decides when it appears");
            // An empty window keeps its size.
            ui.take_available_space();
            return;
        }
        let Some(conditions) = self.conditions(topics).cloned() else {
            ui.take_available_space();
            return;
        };
        let answer = self.answer(topics).cloned();
        let id = answer.as_ref().map_or(&self.topic, |answer| &answer.id);
        let mut area = ScrollArea::vertical()
            .id_salt(("topics-conditions", id))
            .auto_shrink(false);
        if let Some(offset) = self.conditions_offset.take() {
            area = area.vertical_scroll_offset(offset);
        }
        area.show(ui, |ui| {
            if let Some(answer) = &answer {
                self.reply_ui(ui, topics, catalog, answer);
            }
            self.who_ui(ui, topics, catalog, &conditions);
            ui.add_space(4.0);
            self.when_ui(ui, topics, catalog, &conditions);
            ui.add_space(8.0);
        });
    }

    /// The conditions in the window: of an answer, or of the topic itself.
    fn conditions<'d>(&self, topics: &'d Topics) -> Option<&'d Vec<String>> {
        match self.on_topic() {
            true => topics.topic(&self.topic).map(|topic| &topic.conditions),
            false => self.answer(topics).map(|answer| &answer.conditions),
        }
    }

    fn add_condition_ui(&mut self, ui: &mut Ui, topics: &mut Topics, catalog: &Catalog) {
        let names = self.names(topics, catalog);
        let mut added = None;
        let mut property = None;
        ui.menu_button("+ Condition", |ui| {
            for (text, make, hint) in SUBJECTS {
                if text == "Speaker" {
                    let menu = ui.menu_button("Speaker", |ui| {
                        let known = catalog.speakers(topics).into_keys();
                        let known: Vec<_> = known.map(|name| (name.clone(), name)).collect();
                        if let Some((name, new)) = menu_list(ui, &known, Some("New property")) {
                            if new {
                                property = Some(slug(&name, |_| false));
                            } else {
                                added = Some(fresh(&names, make(name)).source());
                            }
                        }
                    });
                    menu.response.on_hover_text(hint);
                } else if ui.button(text).on_hover_text(hint).clicked() {
                    let first = subject_names(&names, &make(String::new()));
                    let first = first.into_iter().next().map(|(name, _)| name);
                    added = Some(fresh(&names, make(first.unwrap_or_default())).source());
                    ui.close();
                }
            }
            let hint = "Written by hand, with and, or, not and brackets";
            if ui.button("Expression").on_hover_text(hint).clicked() {
                added = Some("true and true".to_owned());
                ui.close();
            }
        });
        if let Some(source) = added {
            // It is added at the end.
            self.conditions_offset = Some(10_000.0);
            let end = usize::MAX;
            self.change_condition(topics, "Add Condition", end, Change::Source(source, false));
        }
        if let Some(name) = property {
            self.edit_all(topics, "New Property", None, |topics| {
                topics.speakers_mut().entry(name).or_default();
            });
        }
    }

    /// Whether the answer waits for a choice, and for which ones.
    fn reply_ui(&mut self, ui: &mut Ui, topics: &mut Topics, catalog: &Catalog, answer: &Answer) {
        let target = Target::Answer(answer.id.clone());
        let mut before = Vec::new();
        for (_, other) in topics.answers() {
            for choice in &other.choices {
                if choice.to.contains(&target) {
                    let text = choice.text.shown(&self.language);
                    before.push((other.id.clone(), cut(text, 24)));
                }
            }
        }
        if before.is_empty() && !answer.reply {
            return;
        }
        let mut from = None;
        ui.horizontal_wrapped(|ui| {
            let mut reply = answer.reply;
            let hint = "Without it the answer is also said when somebody asks about the topic";
            let tick = ui.checkbox(&mut reply, "Only after the choice");
            if tick.on_hover_text(hint).changed() {
                self.edit(topics, "Edit Reply", None, |answer| answer.reply = reply);
            }
            for (id, text) in before {
                let link = ui.link(match text.as_str() {
                    "" => EMPTY.to_owned(),
                    text => format!("\"{text}\""),
                });
                let from_text = || self.names(topics, catalog).answer(&id);
                if link.on_hover_ui(|ui| drop(ui.label(from_text()))).clicked() {
                    from = Some(Target::Answer(id));
                }
            }
        });
        if let Some(from) = from {
            self.go_to_target(topics, &from);
        }
    }

    fn who_ui(
        &mut self,
        ui: &mut Ui,
        topics: &mut Topics,
        catalog: &Catalog,
        conditions: &[String],
    ) {
        let fields = fields(conditions);
        let known = catalog.speakers(topics);
        let mut change: Option<(usize, Change)> = None;
        let end = conditions.len();
        ui.horizontal_wrapped(|ui| {
            let names = self.names(topics, catalog);
            // Properties people do not have, but the conditions ask for.
            let mut all: Vec<&String> = known.keys().chain(fields.keys()).collect();
            all.sort_unstable();
            all.dedup();
            if all.is_empty() {
                ui.weak("Anybody. No scene has people with properties yet");
            }
            for name in all {
                let current = fields.get(name);
                let at = current.map_or(end, |(at, _)| *at);
                let one = current.map(|(_, one)| one.clone());
                let one = one.unwrap_or(OneOf {
                    subject: Subject::Speaker(name.clone()),
                    not: false,
                    values: Vec::new(),
                });
                ui.allocate_ui(vec2(250.0, 22.0), |ui| {
                    ui.horizontal(|ui| {
                        label(ui, name);
                        if let Some(found) = one_ui(ui, &names, name, one) {
                            change = Some((at, found));
                        }
                    });
                });
            }
        });
        if let Some((at, change)) = change {
            self.change_condition(topics, "Edit Speaker", at, change);
        }
    }

    fn change_condition(
        &mut self,
        topics: &mut Topics,
        label: &'static str,
        at: usize,
        change: Change,
    ) {
        let (topic, answer) = (self.topic.clone(), self.selection.main().map(str::to_owned));
        let typing = matches!(change, Change::Source(_, true)).then_some("condition");
        self.edit_all(topics, label, typing, |topics| {
            let source = match change {
                Change::Source(source, _) => Some(source),
                Change::Declare(property, value, source) => {
                    let values = topics.speakers_mut().entry(property).or_default();
                    values.insert(value);
                    source
                }
                Change::Remove => None,
            };
            let change = |conditions: &mut Vec<String>| match source {
                Some(source) if at < conditions.len() => conditions[at] = source,
                Some(source) => conditions.push(source),
                None if at < conditions.len() => drop(conditions.remove(at)),
                None => {}
            };
            match answer {
                Some(id) => topics.edit_answer(&id, |answer| change(&mut answer.conditions)),
                None => topics.edit_topic(&topic, |topic| change(&mut topic.conditions)),
            }
        });
    }

    fn when_ui(
        &mut self,
        ui: &mut Ui,
        topics: &mut Topics,
        catalog: &Catalog,
        conditions: &[String],
    ) {
        let shown: Vec<usize> = fields(conditions).into_values().map(|(at, _)| at).collect();
        let mut change: Option<(usize, Change)> = None;
        let names = self.names(topics, catalog);
        for (at, source) in conditions.iter().enumerate() {
            if shown.contains(&at) {
                continue;
            }
            ui.horizontal(|ui| {
                ui.push_id(("topics-when", at), |ui| {
                    if let Some(found) = condition_ui(ui, &names, source) {
                        change = Some((at, found));
                    }
                });
                if ui.small_button("x").on_hover_text("Remove").clicked() {
                    change = Some((at, Change::Remove));
                }
            });
        }
        if let Some((at, change)) = change {
            self.change_condition(topics, "Edit Condition", at, change);
        }
    }
}

/// The size of the button between a subject and its values.
const SIGN: [f32; 2] = [20.0, 16.0];

/// The values one subject can have: `=  smith, guard`.
fn one_ui(ui: &mut Ui, names: &Names<'_>, salt: &str, one: OneOf) -> Option<Change> {
    let source = |one: &OneOf| match one.source() {
        Some(source) => Change::Source(source, false),
        None => Change::Remove,
    };
    let flag = matches!(one.values.first(), Some(Fact::Bool(_)));
    if one.values.is_empty() || flag {
        // The fields stay in columns.
        ui.allocate_space(SIGN.into());
    } else {
        let button = Button::new(if one.not { "≠" } else { "=" }).small();
        let hint = "One of these, or none of these";
        if ui.add_sized(SIGN, button).on_hover_text(hint).clicked() {
            let not = !one.not;
            return Some(source(&OneOf { not, ..one }));
        }
    }
    let texts: Vec<String> = one.values.iter().map(|value| names.value(value)).collect();
    let text = match texts.is_empty() {
        true => "any".to_owned(),
        false => texts.join(", "),
    };
    let known = || {
        let mut known = known_values(names, &one.subject);
        // A flag is one of two, even when everybody is alike.
        if known.iter().any(|value| matches!(value, Fact::Bool(_))) {
            known = vec![Fact::Bool(true), Fact::Bool(false)];
        }
        let more = one.values.iter().filter(|value| !known.contains(value));
        let more: Vec<Fact> = more.cloned().collect();
        known.extend(more);
        known
    };
    let ticked = Several {
        salt,
        text: &text,
        width: 128.0,
    }
    .show(ui, || {
        let line = |value: Fact| {
            let text = names.value(&value);
            let note = match &value {
                Fact::String(id) if *id != text => id.clone(),
                _ => String::new(),
            };
            Tick {
                text,
                note,
                on: one.values.contains(&value),
            }
        };
        known().into_iter().map(line).collect()
    });
    let mut new = one.clone();
    match ticked? {
        Ticked::Clear => new.values.clear(),
        Ticked::Turn(at) => {
            let value = known().into_iter().nth(at)?;
            if new.values.contains(&value) {
                new.values.retain(|it| *it != value);
            } else {
                // A flag has one other value, so it takes its place.
                if matches!(value, Fact::Bool(_)) {
                    new.values.clear();
                }
                new.values.push(value);
            }
        }
        Ticked::New(text) => {
            let numbers = matches!(known().first(), Some(Fact::Number(_)));
            match text.parse::<f64>() {
                Ok(number) if numbers => new.values.push(Fact::Number(number)),
                _ => {
                    new.values.push(Fact::String(text.clone()));
                    if let Subject::Speaker(name) = &new.subject {
                        return Some(Change::Declare(name.clone(), text, new.source()));
                    }
                }
            }
        }
    }
    Some(source(&new))
}

/// The kind of a subject and its name. Returns the new one.
fn subject_ui(ui: &mut Ui, names: &Names<'_>, subject: &Subject) -> Option<Subject> {
    let mut changed = None;
    ComboBox::from_id_salt("kind")
        .width(76.0)
        .selected_text(kind(subject))
        .show_ui(ui, |ui| {
            for (text, make, hint) in SUBJECTS {
                let same = kind(subject) == text;
                let label = ui.selectable_label(same, text).on_hover_text(hint);
                if label.clicked() && !same {
                    let first = subject_names(names, &make(String::new()));
                    let first = first.into_iter().next().map(|(name, _)| name);
                    changed = Some(make(first.unwrap_or_default()));
                }
            }
        });
    let known = subject_names(names, subject);
    let picked = Pick {
        salt: "name",
        current: Some(subject.name()),
        blank: None,
        width: 170.0,
        free: true,
    }
    .show(ui, choices(&known));
    if let Some(Some(name)) = picked {
        // These are names in an expression, so not every letter will do.
        let plain = matches!(subject, Subject::Memory(_) | Subject::Speaker(_));
        changed = Some(
            subject.named(match plain && !known.iter().any(|(it, _)| *it == name) {
                true => slug(&name, |_| false),
                false => name,
            }),
        );
    }
    changed
}

fn condition_ui(ui: &mut Ui, names: &Names<'_>, source: &str) -> Option<Change> {
    let one = OneOf::parse(source);
    // Texts have no order, so all there is to choose is which of them.
    let one = one.filter(|one| one.values.len() > 1 || matches!(one.values[0], Fact::String(_)));
    if let Some(one) = one {
        let new = subject_ui(ui, names, &one.subject);
        let found = one_ui(ui, names, "values", one.clone());
        let Some(subject) = new else {
            return found;
        };
        return Some(Change::Source(fresh(names, subject).source(), false));
    }
    let Some(mut row) = Row::parse(source) else {
        let mut text = source.to_owned();
        let error = Expr::parse(source).err().map(|error| error.to_string());
        let changed = expression_ui(ui, &mut text, error);
        return changed.then_some(Change::Source(text, true));
    };
    let mut changed = false;
    let mut typing = false;
    if let Some(subject) = subject_ui(ui, names, &row.subject) {
        let same_kind = kind(&subject) == kind(&row.subject);
        let new = fresh(names, subject);
        let same = std::mem::discriminant(&new.value) == std::mem::discriminant(&row.value);
        // The comparison stays while it makes sense for the new type.
        if same && same_kind {
            row.subject = new.subject;
        } else {
            row = new;
        }
        changed = true;
    }
    if !matches!(row.value, Fact::Bool(_)) {
        ComboBox::from_id_salt("compare")
            .width(40.0)
            .selected_text(sign(row.compare))
            .show_ui(ui, |ui| {
                for compare in Compare::ALL {
                    if compare.suits(&row.value) {
                        let value = ui.selectable_value(&mut row.compare, compare, sign(compare));
                        changed |= value.clicked();
                    }
                }
            });
    }
    if row.compare == Compare::NotEqual
        && let Fact::Bool(value) = &mut row.value
    {
        *value = !*value;
        row.compare = Compare::Equal;
    }
    if value_ui(ui, "value", names, &mut row.value) {
        changed = true;
        typing = matches!(row.value, Fact::Number(_));
    }
    if let Subject::Visits(id) | Subject::Item(id) | Subject::Equipped(id) = &row.subject {
        let note = match &row.subject {
            Subject::Visits(_) => names.answer(id),
            _ => names.item(id).to_owned(),
        };
        if note != *id {
            ui.weak(note);
        }
    }
    changed.then(|| Change::Source(row.source(), typing))
}

/// An expression that is written by hand.
pub fn expression_ui(ui: &mut Ui, source: &mut String, error: Option<String>) -> bool {
    let color = error.as_ref().map(|_| error_color(ui));
    let width = (ui.available_width() - 30.0).max(120.0);
    let field = TextEdit::singleline(source)
        .font(TextStyle::Monospace)
        .text_color_opt(color)
        .desired_width(width);
    let response = ui.add(field);
    let changed = response.changed();
    if let Some(error) = error {
        response.on_hover_text(error);
    }
    changed
}
