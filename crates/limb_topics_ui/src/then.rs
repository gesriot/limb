//! What happens when an answer is said: effects, new topics, choices and the
//! way the conversation goes on.

use egui::{Button, ComboBox, CursorIcon, DragValue, Id, RichText, Sense, Stroke, TextEdit, Ui};
use limb_gameplay::{Effect, Fact, JournalStatus};
use limb_topics::{
    Answer, Assign, Catalog, EffectRow, Keys, Kind, Place, Subject, Target, Then, Topics, files,
    status_name,
};

use crate::{
    Editor, Part,
    describe::Names,
    fields::label,
    links::{Act, LinkMenu, Node, Pin, landing},
    pick::{Choice, Pick},
    when::{choices, expression_ui, subject_names, value_ui},
};

const STATUSES: [JournalStatus; 3] = [
    JournalStatus::Active,
    JournalStatus::Done,
    JournalStatus::Failed,
];

/// What the user did to an effect.
enum Change {
    Source(String, bool),
    /// The text of a journal entry: its key, a language and the text.
    Entry(String, String, String),
    Remove,
}

impl Editor {
    pub(crate) fn then_ui(
        &mut self,
        ui: &mut Ui,
        topics: &mut Topics,
        catalog: &Catalog,
        keys: &Keys,
        answer: &Answer,
    ) {
        self.choices_ui(ui, topics, catalog, keys, answer);
        let languages = self.languages();
        let mut change = None;
        let names = self.names(topics, catalog);
        for (at, source) in answer.effects.iter().enumerate() {
            ui.push_id(("topics-then", at), |ui| {
                if let Some(found) = effect_ui(ui, &names, &languages, source) {
                    change = Some((at, found));
                }
            });
        }
        if let Some((at, change)) = change {
            match change {
                Change::Source(source, typing) => {
                    let field = typing.then_some("effect");
                    self.edit(topics, "Edit Effect", field, |answer| {
                        answer.effects[at] = source;
                    });
                }
                Change::Entry(key, language, text) => {
                    self.edit_all(topics, "Edit Journal", Some("journal"), |topics| {
                        let entry = topics.journal_mut().entry(key).or_default();
                        entry.set(&language, text);
                    });
                }
                Change::Remove => self.edit(topics, "Remove Effect", None, |answer| {
                    answer.effects.remove(at);
                }),
            }
        }
        self.opens_ui(ui, topics, catalog, answer);
        self.goes_on_ui(ui, topics, catalog, answer);
    }

    /// The head of the result. It does not scroll away, so that there is
    /// always a way to add something.
    pub(crate) fn then_head_ui(
        &mut self,
        ui: &mut Ui,
        topics: &mut Topics,
        catalog: &Catalog,
        keys: &Keys,
        answer: &Answer,
    ) {
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let color = Part::Then.color(ui);
            ui.label(RichText::new("Result").strong().color(color));
            let topic = topics.topic(&self.topic);
            let talks = topic.is_some_and(|topic| topic.kind != Kind::Call);
            let hint = "Something the player can reply. The topics wait for it";
            let button = ui.add_enabled(talks, Button::new("+ Choice"));
            let button = button.on_disabled_hover_text("Nobody can reply to a call");
            if button.on_hover_text(hint).clicked() {
                let id = answer.id.clone();
                // One that waits for its text is as good as a new one.
                let mut choices = answer.choices.iter();
                let blank = choices.find(|it| it.text.is_empty() && it.to.is_empty());
                let choice = blank.map(|it| it.id.clone()).or_else(|| {
                    self.edit_all(topics, "Add Choice", None, |topics| {
                        topics.edit_answer(&id, |answer| answer.add_choice(Vec::new()))
                    })
                });
                self.answer_tree.fold(&id, true);
                if let Some(choice) = choice {
                    self.new_field = Some(choice_field(&id, &choice, &self.language));
                }
            }
            self.add_effect_ui(ui, topics, catalog, keys, answer);
        });
    }

    fn add_effect_ui(
        &mut self,
        ui: &mut Ui,
        topics: &mut Topics,
        catalog: &Catalog,
        keys: &Keys,
        answer: &Answer,
    ) {
        let mut added = None;
        let mut opens = None;
        ui.menu_button("+ Effect", |ui| {
            let names = self.names(topics, catalog);
            let mut item = |ui: &mut Ui, text: &str, hint: &str, source: &dyn Fn() -> String| {
                if ui.button(text).on_hover_text(hint).clicked() {
                    added = Some(source());
                    ui.close();
                }
            };
            let first = |subject: Subject| {
                let known = subject_names(&names, &subject).into_iter();
                // The clock belongs to the engine.
                let mut known = known.filter(|(name, _)| !name.starts_with("time."));
                known.next().map_or(String::new(), |(name, _)| name)
            };
            let assign = |subject: Subject| {
                let subject = subject.named(first(subject.clone()));
                let value = match &subject {
                    Subject::Fact(name) => catalog.facts.facts.get(name),
                    name => catalog.facts.speaker.get(name.name()),
                };
                let (assign, value) = match value {
                    Some(Fact::Number(_)) => (Assign::Add, Fact::Number(1.0)),
                    Some(Fact::String(text)) => (Assign::Set, Fact::String(text.clone())),
                    _ => (Assign::Set, Fact::Bool(true)),
                };
                EffectRow::Assign(subject, assign, value).source()
            };
            let none = String::new;
            item(
                ui,
                "Set a fact",
                "Change something about the world",
                &|| assign(Subject::Fact(none())),
            );
            item(
                ui,
                "Remember",
                "Change what this speaker remembers about the player",
                &|| assign(Subject::Memory(none())),
            );
            // The quest the user looked at last is the most likely one.
            let quests = self.quests(topics, catalog);
            let group = || {
                let first = quests.first().map(|(id, _)| id.clone());
                self.quest.clone().or(first)
            };
            item(ui, "Journal entry", "Write into the journal", &|| {
                let entries = files::quest_entries(topics);
                let journal = topics.journal();
                let taken = |key: &str| {
                    let mut used = entries.values().flatten();
                    journal.contains_key(key) || used.any(|it| it == key)
                };
                EffectRow::Journal {
                    group: group().unwrap_or_default(),
                    key: keys.journal(taken),
                }
                .source()
            });
            item(
                ui,
                "Quest status",
                "Finish a quest, or let it fail",
                &|| EffectRow::Status(group().unwrap_or_default(), JournalStatus::Done).source(),
            );
            item(ui, "Give an item", "The player gets it", &|| {
                EffectRow::Give(first(Subject::Item(none())), 1).source()
            });
            item(ui, "Take an item", "The player loses it", &|| {
                EffectRow::Take(first(Subject::Item(none())), 1).source()
            });
            item(
                ui,
                "Say it once",
                "This speaker never says this answer again",
                &|| EffectRow::Close(answer.id.clone()).source(),
            );
            item(
                ui,
                "Event",
                "A script hears of it and does the rest",
                &|| EffectRow::Event("name".to_owned()).source(),
            );
            item(ui, "Expression", "Written by hand", &|| {
                "event(\"a\" )".to_owned()
            });
            ui.separator();
            let hint = "The player can ask about it from now on, even if no text names it";
            ui.menu_button("Open a topic", |ui| {
                for (id, _) in topics.of(Kind::Topic) {
                    if *id != self.topic && ui.button(names.topic(id)).clicked() {
                        opens = Some(id.to_owned());
                        ui.close();
                    }
                }
            })
            .response
            .on_hover_text(hint);
        });
        if added.is_some() || opens.is_some() {
            // They are added at the end.
            self.result_offset = Some(10_000.0);
        }
        if let Some(source) = added {
            self.edit(topics, "Add Effect", None, |answer| {
                answer.effects.push(source);
            });
        }
        if let Some(id) = opens {
            self.edit(topics, "Open Topic", None, |answer| {
                if !answer.opens.contains(&id) {
                    answer.opens.push(id);
                }
            });
        }
    }

    fn opens_ui(&mut self, ui: &mut Ui, topics: &mut Topics, catalog: &Catalog, answer: &Answer) {
        if answer.opens.is_empty() {
            return;
        }
        let mut gone = None;
        let mut target = None;
        ui.horizontal_wrapped(|ui| {
            label(ui, "Opens");
            for (at, id) in answer.opens.iter().enumerate() {
                if ui.link(self.names(topics, catalog).topic(id)).clicked() {
                    target = Some(id.clone());
                }
                if ui.small_button("x").on_hover_text("Remove").clicked() {
                    gone = Some(at);
                }
            }
        });
        if let Some(at) = gone {
            self.edit(topics, "Open Topic", None, |answer| {
                answer.opens.remove(at);
            });
        }
        if target.is_some() {
            let place = Place {
                topic: target,
                ..Place::default()
            };
            self.go_to(topics, &place);
        }
    }

    fn choices_ui(
        &mut self,
        ui: &mut Ui,
        topics: &mut Topics,
        catalog: &Catalog,
        keys: &Keys,
        answer: &Answer,
    ) {
        let languages = self.languages();
        let from = Node::Answer(answer.id.clone());
        let mut typed = None;
        let mut gone = None;
        let mut added = None;
        let mut dragged = None;
        let mut tops = Vec::new();
        let selected = self.selection.choice();
        let show = std::mem::take(&mut self.show_choice);
        let mut menu = LinkMenu::new(self.names(topics, catalog), self.quests(topics, catalog));
        for (at, choice) in answer.choices.iter().enumerate() {
            let pin = Pin::Choice(choice.id.clone());
            tops.push(ui.cursor().top());
            let row = ui.horizontal(|ui| {
                let name = ui.scope(|ui| label(ui, "Choice")).response.rect;
                let id = Id::new(("topics-choice-name", &answer.id, &choice.id));
                let name = ui.interact(name, id, Sense::drag());
                if name.dragged() || name.drag_stopped() {
                    dragged = Some((at, name.drag_stopped()));
                }
                name.on_hover_cursor(CursorIcon::Grab)
                    .on_hover_text("Drag to put it higher or lower");
                for language in &languages {
                    let mut text = choice.text.get(language).to_owned();
                    let width = 260.0 / languages.len() as f32 + 40.0;
                    let id = choice_field(&answer.id, &choice.id, language);
                    let field = TextEdit::singleline(&mut text)
                        .id(id)
                        .hint_text("What the player can say")
                        .desired_width(width);
                    let field = ui.add(field);
                    if self.new_field == Some(id) {
                        added = Some(field.clone());
                    }
                    if field.changed() {
                        typed = Some((at, language.clone(), text));
                    }
                }
                let hint = "What follows it: the first that fits, from the top";
                let button = ui.menu_button("Leads to +", |ui| menu.show(ui, &from, &pin));
                button.response.on_hover_text(hint);
                let hint = "Remove. Replies that nothing else leads to go as well";
                if ui.small_button("x").on_hover_text(hint).clicked() {
                    gone = Some(choice.id.clone());
                }
            });
            if selected.as_ref().is_some_and(|(_, id)| *id == choice.id) {
                let rect = row.response.rect;
                let line = Stroke::new(3.0, ui.visuals().hyperlink_color);
                ui.painter().vline(rect.left() - 5.0, rect.y_range(), line);
                if show {
                    row.response.scroll_to_me(None);
                }
            }
            for target in &choice.to {
                ui.horizontal(|ui| {
                    label(ui, "");
                    let to = match target {
                        Target::Topic(id) => Node::Topic(id.clone()),
                        Target::Answer(id) => Node::Answer(id.clone()),
                    };
                    let text = format!("➡ {}", self.names(topics, catalog).target(target));
                    if ui.link(text).clicked() {
                        menu.acts.push(Act::Go(to.clone()));
                    }
                    if ui.small_button("x").on_hover_text("Unlink").clicked() {
                        menu.acts.push(Act::Unlink(from.clone(), pin.clone(), to));
                    }
                });
            }
        }
        let mut acts = menu.acts;
        tops.push(ui.cursor().top());
        if let Some((from, dropped)) = dragged
            && let Some(pos) = ui.input(|input| input.pointer.interact_pos())
        {
            let place = landing(&tops, from, pos.y);
            if dropped {
                let choice = (answer.id.clone(), answer.choices[from].id.clone());
                acts.push(Act::MoveChoice(choice, place));
            } else {
                let line = Stroke::new(2.0, ui.visuals().hyperlink_color);
                let y = tops[place] - ui.spacing().item_spacing.y / 2.0;
                ui.painter().hline(ui.max_rect().x_range(), y, line);
                ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
            }
        }
        if let Some(field) = added {
            self.focus_new(&field);
        }
        if let Some((at, language, text)) = typed {
            self.edit(topics, "Edit Choice", Some("choice"), |answer| {
                answer.choices[at].text.set(&language, text);
            });
        }
        if let Some(choice) = gone {
            let answer = answer.id.clone();
            self.edit_all(topics, "Remove Choice", None, |topics| {
                topics.remove_choice(&answer, &choice);
            });
        }
        for act in acts {
            self.act(topics, catalog, keys, act);
        }
    }

    fn goes_on_ui(&mut self, ui: &mut Ui, topics: &mut Topics, catalog: &Catalog, answer: &Answer) {
        if !answer.choices.is_empty() && answer.then == Then::Continue {
            return;
        }
        let mut change = None;
        ui.horizontal(|ui| {
            label(ui, "After it");
            let graph = matches!(answer.then, Then::Dialogue(_));
            let hint = "The player can ask on";
            let goes = ui.selectable_label(answer.then == Then::Continue, "Talk goes on");
            if goes.on_hover_text(hint).clicked() {
                change = Some(Then::Continue);
            }
            if ui
                .selectable_label(answer.then == Then::End, "The end")
                .clicked()
            {
                change = Some(Then::End);
            }
            let hint = "A scene with branches takes over";
            let label = ui.selectable_label(graph, "Dialogue graph");
            if label.on_hover_text(hint).clicked() && !graph {
                let first = catalog.dialogues.first().cloned();
                change = Some(Then::Dialogue(first.unwrap_or_default()));
            }
            if let Then::Dialogue(path) = &answer.then {
                let picked = Pick {
                    salt: "topics-graph",
                    current: Some(path),
                    blank: None,
                    width: 220.0,
                    free: true,
                }
                .show(ui, catalog.dialogues.iter().map(|it| Choice::plain(it)));
                change = picked.flatten().map(Then::Dialogue).or(change.take());
            }
        });
        if let Some(then) = change {
            self.edit(topics, "Edit End", None, |answer| answer.then = then);
        }
    }
}

fn choice_field(answer: &str, choice: &str, language: &str) -> Id {
    Id::new(("topics-choice", answer, choice, language))
}

fn effect_ui(ui: &mut Ui, names: &Names<'_>, languages: &[String], source: &str) -> Option<Change> {
    let mut change = None;
    let row = EffectRow::parse(source);
    ui.horizontal(|ui| {
        change = match row.clone() {
            Some(row) => row_ui(ui, names, row),
            None => {
                label(ui, "Expression");
                let error = Effect::parse(source).err().map(|error| error.to_string());
                let mut text = source.to_owned();
                expression_ui(ui, &mut text, error).then_some(Change::Source(text, true))
            }
        };
        if ui.small_button("x").on_hover_text("Remove").clicked() {
            change = Some(Change::Remove);
        }
    });
    if let Some(EffectRow::Journal { key, .. }) = &row {
        let own = names.topics.journal().get(key);
        let elsewhere = names.catalog.text(names.language, key);
        if let Some(text) = elsewhere.filter(|_| own.is_none()) {
            // The text belongs to another file of the project.
            ui.weak(text);
            return change;
        }
        for language in languages {
            ui.horizontal(|ui| {
                label(ui, "");
                let mut text = own.map_or("", |text| text.get(language)).to_owned();
                let field = TextEdit::multiline(&mut text)
                    .id(ui.id().with(("topics-journal", key, language)))
                    .hint_text(format!("What the journal says ({language})"))
                    .desired_rows(2)
                    .desired_width(ui.available_width() - 30.0);
                if ui.add(field).changed() {
                    change = Some(Change::Entry(key.clone(), language.clone(), text));
                }
            });
        }
    }
    change
}

fn row_ui(ui: &mut Ui, names: &Names<'_>, mut row: EffectRow) -> Option<Change> {
    let catalog = names.catalog;
    let mut changed = false;
    let mut typing = false;
    let pick = |ui: &mut Ui, salt: &str, current: &str, known: &[(String, String)]| {
        Pick {
            salt,
            current: Some(current),
            blank: None,
            width: 170.0,
            free: true,
        }
        .show(ui, choices(known))
        .flatten()
    };
    let groups = || -> Vec<(String, String)> {
        let known = catalog.facts.journal.keys();
        let mut ids: Vec<&String> = known.chain(names.topics.quests().keys()).collect();
        ids.sort();
        ids.dedup();
        let ids = ids.into_iter();
        ids.map(|id| (id.clone(), names.quest(id).to_owned()))
            .collect()
    };
    match &mut row {
        EffectRow::Assign(subject, assign, value) => {
            label(
                ui,
                match subject {
                    Subject::Memory(_) => "Remember",
                    _ => "Set",
                },
            );
            let mut known = subject_names(names, subject);
            known.retain(|(name, _)| !name.starts_with("time."));
            if let Some(name) = pick(ui, "name", subject.name(), &known) {
                let example = match subject {
                    Subject::Fact(_) => catalog.facts.facts.get(&name),
                    _ => catalog.facts.speaker.get(&name),
                };
                if let Some(example) = example
                    && std::mem::discriminant(example) != std::mem::discriminant(value)
                {
                    *value = example.clone();
                    *assign = Assign::Set;
                }
                *subject = subject.named(name);
                changed = true;
            }
            if matches!(value, Fact::Number(_)) {
                ComboBox::from_id_salt("assign")
                    .width(44.0)
                    .selected_text(assign.source())
                    .show_ui(ui, |ui| {
                        for it in Assign::ALL {
                            changed |= ui.selectable_value(assign, it, it.source()).clicked();
                        }
                    });
            } else {
                ui.label("=");
            }
            if value_ui(ui, "value", names, value) {
                changed = true;
                typing = matches!(value, Fact::Number(_));
            }
        }
        EffectRow::Journal { group, key } => {
            label(ui, "Journal");
            if let Some(name) = pick(ui, "group", group, &groups()) {
                *group = name;
                changed = true;
            }
            let entries = names.topics.journal().iter();
            let entries: Vec<_> = entries
                .map(|(key, text)| (key.clone(), text.shown(names.language).to_owned()))
                .collect();
            if let Some(name) = pick(ui, "entry", key, &entries) {
                *key = name;
                changed = true;
            }
        }
        EffectRow::Status(group, status) => {
            label(ui, "Quest");
            if let Some(name) = pick(ui, "group", group, &groups()) {
                *group = name;
                changed = true;
            }
            for it in STATUSES {
                changed |= ui.selectable_value(status, it, status_name(it)).clicked();
            }
        }
        EffectRow::Give(..) | EffectRow::Take(..) => {
            let gives = matches!(row, EffectRow::Give(..));
            label(ui, if gives { "Give" } else { "Take" });
            if let EffectRow::Give(item, count) | EffectRow::Take(item, count) = &mut row {
                let known = subject_names(names, &Subject::Item(String::new()));
                if let Some(name) = pick(ui, "item", item, &known) {
                    *item = name;
                    changed = true;
                }
                if ui.add(DragValue::new(count).range(1..=u32::MAX)).changed() {
                    changed = true;
                    typing = true;
                }
                let name = names.item(item);
                if name != item {
                    ui.weak(name);
                }
            }
        }
        EffectRow::Close(id) => {
            label(ui, "Never again");
            let known = subject_names(names, &Subject::Visits(String::new()));
            if let Some(name) = pick(ui, "answer", id, &known) {
                *id = name;
                changed = true;
            }
            ui.weak(names.answer(id));
        }
        EffectRow::Event(name) => {
            label(ui, "Event");
            if ui
                .add(TextEdit::singleline(name).desired_width(170.0))
                .changed()
            {
                changed = true;
                typing = true;
            }
        }
    }
    changed.then(|| Change::Source(row.source(), typing))
}
