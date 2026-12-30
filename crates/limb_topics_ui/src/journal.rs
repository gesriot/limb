//! The journal: quests, their entries and the answers that write them.

use std::{collections::BTreeMap, sync::Arc};

use egui::{Button, Key, Label, RichText, ScrollArea, Sense, TextEdit, TextStyle, Ui};
use limb_topics::{Catalog, EffectRow, Keys, MoveTo, Place, Quest, Text, Topics, files, quoted};

use crate::{
    Editor, Focus, Part, Section,
    describe::{EMPTY, Names, cut},
    links::writes,
    naming::What,
    text_field,
};

pub type Writers = BTreeMap<String, Vec<String>>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Command {
    New,
    Delete,
    Move(MoveTo),
}

impl Names<'_> {
    /// The title of a quest, from this file or from another one.
    pub fn quest<'n>(&'n self, id: &'n str) -> &'n str {
        let own = self.topics.quests().get(id);
        let own = own.and_then(|quest| quest.title.as_ref());
        let title = match own {
            Some(title) => title.shown(self.language),
            None => self.catalog.journal_title(self.language, id),
        };
        if title.is_empty() { id } else { title }
    }

    /// The text of a journal entry, from this file or from another one.
    pub fn entry(&self, key: &str) -> &str {
        let own = self.topics.journal().get(key);
        own.map(|text| text.shown(self.language))
            .filter(|text| !text.is_empty())
            .or_else(|| self.catalog.text(self.language, key))
            .unwrap_or_default()
    }
}

impl Editor {
    /// Every quest of the project with its title.
    pub(crate) fn quests(&self, topics: &Topics, catalog: &Catalog) -> Vec<(String, String)> {
        let used = files::quest_entries(topics).into_keys();
        let known = catalog.facts.journal.keys().cloned();
        let mut ids: Vec<String> = used.chain(known).collect();
        ids.sort();
        ids.dedup();
        let names = self.names(topics, catalog);
        let title = |id: &str| names.quest(id).to_owned();
        ids.into_iter().map(|id| (id.clone(), title(&id))).collect()
    }

    pub(crate) fn choose_quest(&mut self, topics: &Topics, id: &str) {
        self.section = Section::Journal;
        self.history.close();
        if self.quest.as_deref() != Some(id) {
            self.quest = Some(id.to_owned());
            self.entry = None;
        }
        let entries = files::quest_entries(topics).remove(id).unwrap_or_default();
        match self.entry.clone().or_else(|| entries.first().cloned()) {
            Some(entry) => self.choose_entry(topics, &entry),
            None => self.on_entry = true,
        }
    }

    /// Fill the fields with an entry. The conditions are those of the answer
    /// that writes it.
    pub(crate) fn choose_entry(&mut self, topics: &Topics, key: &str) {
        self.entry = Some(key.to_owned());
        self.on_entry = true;
        let writers = self.writers(topics);
        let writers = writers.get(key).map(Vec::as_slice).unwrap_or_default();
        let main = self.selection.main();
        if !writers.iter().any(|id| Some(id.as_str()) == main)
            && let Some((topic, answer)) = writers.first().and_then(|id| topics.answer(id))
        {
            self.choose_topic(topic);
            self.selection.only(&answer.id);
        }
    }

    /// Answers that write every entry.
    pub(crate) fn writers(&mut self, topics: &Topics) -> Arc<Writers> {
        let version = self.version();
        self.writers.get(version, || {
            let mut writers = Writers::new();
            for (_, answer) in topics.answers() {
                for (_, key) in answer.effects.iter().filter_map(|it| writes(it)) {
                    writers.entry(key).or_default().push(answer.id.clone());
                }
            }
            writers
        })
    }

    /// Whether the fields have an answer that writes the chosen entry.
    pub(crate) fn has_writer(&mut self, topics: &Topics) -> bool {
        let writers = self.writers(topics);
        let entry = self.entry.as_ref().and_then(|entry| writers.get(entry));
        let main = self.selection.main();
        entry.is_some_and(|ids| ids.iter().any(|id| Some(id.as_str()) == main))
    }

    pub(crate) fn quests_ui(&mut self, ui: &mut Ui, topics: &mut Topics, catalog: &Catalog) {
        ui.horizontal(|ui| {
            if ui.button("+ Quest").clicked() {
                self.start_naming(What::Quest);
            }
            let own = self.quest.as_ref();
            let own = own.filter(|id| topics.quests().contains_key(*id)).cloned();
            let button = ui.add_enabled(own.is_some(), Button::new("Delete"));
            let hint = "With its entries. Answers stop writing them";
            if button.on_hover_text(hint).clicked()
                && let Some(id) = own
            {
                self.delete_quest(topics, &id);
            }
        });
        let quests = self.quests(topics, catalog);
        if quests.is_empty() {
            ui.weak("No quests yet");
        }
        let height = ui.spacing().interact_size.y;
        let mut chosen = None;
        ScrollArea::vertical()
            .id_salt("topics-quests")
            .auto_shrink(false)
            .show_rows(ui, height, quests.len(), |ui, rows| {
                for (id, title) in &quests[rows] {
                    let same = self.quest.as_ref() == Some(id);
                    let button = Button::selectable(same, title).truncate();
                    let width = ui.available_width();
                    let button = button.min_size([width, height].into());
                    if ui.add(button).on_hover_text(id).clicked() {
                        chosen = Some(id.clone());
                    }
                }
            });
        if let Some(id) = chosen {
            self.focus = Focus::List;
            self.entry = self
                .entry
                .take()
                .filter(|_| self.quest.as_ref() == Some(&id));
            self.choose_quest(topics, &id);
        }
    }

    fn delete_quest(&mut self, topics: &mut Topics, id: &str) {
        let entries = files::quest_entries(topics).remove(id).unwrap_or_default();
        self.edit_all(topics, "Delete Quest", None, |topics| {
            for key in entries {
                forget(topics, &key);
            }
            topics.quests_mut().remove(id);
        });
        self.quest = None;
        self.entry = None;
    }

    pub(crate) fn quest_head_ui(&mut self, ui: &mut Ui, topics: &mut Topics, catalog: &Catalog) {
        let Some(id) = self.quest.clone() else {
            ui.heading("Journal");
            return;
        };
        let title = topics
            .quests()
            .get(&id)
            .and_then(|quest| quest.title.clone());
        let Some(title) = title else {
            let quests = self.quests(topics, catalog);
            let title = quests.into_iter().find(|(quest, _)| *quest == id);
            let title = Label::new(RichText::new(title.map_or(id, |it| it.1)).heading());
            let hint = "The title is a text of the project, not of this file";
            ui.add(title.truncate()).on_hover_text(hint);
            return;
        };
        for language in self.languages() {
            let mut text = title.get(&language).to_owned();
            let field = TextEdit::singleline(&mut text)
                .id(ui.id().with(("topics-quest", &id, &language)))
                .hint_text(format!("Title ({language})"))
                .font(TextStyle::Heading)
                .desired_width(f32::INFINITY);
            if ui.add(field).changed() {
                self.edit_all(topics, "Edit Title", Some("quest"), |topics| {
                    let quest = topics.quests_mut().entry(id.clone()).or_default();
                    quest.title.get_or_insert_default().set(&language, text);
                });
            }
        }
        ui.weak(&id).on_hover_text("ID");
    }

    pub(crate) fn entries_ui(
        &mut self,
        ui: &mut Ui,
        topics: &mut Topics,
        catalog: &Catalog,
        keys: &Keys,
    ) {
        let Some(quest) = self.quest.clone() else {
            ui.weak("Add a quest to begin");
            return;
        };
        let entries = files::quest_entries(topics)
            .remove(&quest)
            .unwrap_or_default();
        let mut command = None;
        ui.horizontal(|ui| {
            let some = self.entry.is_some();
            let mut button = |text: &str, hint: &str, enabled: bool, value| {
                let button = ui.add_enabled(enabled, Button::new(text).small());
                if button.on_hover_text(hint).clicked() {
                    command = Some(value);
                }
            };
            button(
                "+ Entry",
                "Ins. It goes below the chosen one",
                true,
                Command::New,
            );
            let hint = "Del. Answers stop writing it";
            button("Delete", hint, some, Command::Delete);
            button("⬆", "Alt+Up", some, Command::Move(MoveTo::Up));
            button("⬇", "Alt+Down", some, Command::Move(MoveTo::Down));
        });
        if entries.is_empty() {
            ui.weak("No entries yet. An answer writes them when it is said");
        }
        let writers = self.writers(topics);
        let mut entry = None;
        let mut writer = None;
        ScrollArea::vertical()
            .id_salt(("topics-entries", &quest))
            .auto_shrink(false)
            .show(ui, |ui| {
                let names = self.names(topics, catalog);
                for (number, key) in entries.iter().enumerate() {
                    let text = match names.entry(key).trim() {
                        "" => EMPTY.to_owned(),
                        text => cut(text, 160),
                    };
                    let same = self.entry.as_ref() == Some(key);
                    let text = format!("{}. {text}", number + 1);
                    let button = Button::selectable(same && self.on_entry, text).wrap();
                    let button = button.min_size([ui.available_width(), 0.0].into());
                    if ui.add(button).clicked() {
                        entry = Some(key.clone());
                    }
                    let writers = writers.get(key).map(Vec::as_slice).unwrap_or_default();
                    ui.indent(key, |ui| {
                        if writers.is_empty() {
                            ui.weak("no answer writes it");
                        }
                        for id in writers {
                            let topic = topics.answer(id).map_or("", |(topic, _)| topic);
                            let text = format!("{}: {}", names.topic(topic), names.answer(id));
                            let main = self.selection.main() == Some(id);
                            let color = match main && !self.on_entry && same {
                                true => ui.visuals().strong_text_color(),
                                false => Part::Who.color(ui),
                            };
                            let label = Label::new(RichText::new(text).color(color)).truncate();
                            let label = label.selectable(false).sense(Sense::click());
                            if ui.add(label).clicked() {
                                writer = Some((key.clone(), id.clone()));
                            }
                        }
                    });
                }
            });
        if let Some(key) = entry {
            self.focus = Focus::Tree;
            self.history.close();
            self.choose_entry(topics, &key);
        }
        if let Some((key, id)) = writer {
            self.choose_entry(topics, &key);
            if let Some((topic, _)) = topics.answer(&id) {
                self.turn_to(topics, topic, &id);
            }
        }
        if let Some(command) = command {
            self.focus = Focus::Tree;
            self.entry_command(topics, keys, command);
        }
    }

    fn entry_command(&mut self, topics: &mut Topics, keys: &Keys, command: Command) {
        let Some(quest) = self.quest.clone() else {
            return;
        };
        let chosen = self.entry.clone();
        match command {
            Command::New => {
                let key = self.add_entry(topics, keys, &quest, "");
                self.new_field = Some(text_field(&key, &self.language));
                self.choose_entry(topics, &key);
            }
            Command::Delete => {
                let Some(key) = chosen else {
                    return;
                };
                let entries = files::quest_entries(topics)
                    .remove(&quest)
                    .unwrap_or_default();
                let at = entries.iter().position(|it| *it == key).unwrap_or_default();
                let near = entries.get(at + 1).or(entries.get(at.wrapping_sub(1)));
                self.edit_all(topics, "Delete Entry", None, |topics| forget(topics, &key));
                self.entry = None;
                if let Some(near) = near {
                    self.choose_entry(topics, near);
                }
            }
            Command::Move(to) => {
                let Some(key) = chosen else {
                    return;
                };
                self.edit_entries(topics, "Move Entry", &quest, |entries| {
                    let at = entries.iter().position(|it| *it == key);
                    let Some(at) = at else {
                        return;
                    };
                    let next = match to {
                        MoveTo::Up => at.saturating_sub(1),
                        MoveTo::First => 0,
                        MoveTo::Last => entries.len() - 1,
                        _ => (at + 1).min(entries.len() - 1),
                    };
                    let key = entries.remove(at);
                    entries.insert(next, key);
                });
            }
        }
    }

    /// Change the list of a quest. What answers have added to it is written
    /// down first, so that every entry has a place.
    fn edit_entries(
        &mut self,
        topics: &mut Topics,
        label: &'static str,
        quest: &str,
        change: impl FnOnce(&mut Vec<String>),
    ) {
        let mut entries = files::quest_entries(topics)
            .remove(quest)
            .unwrap_or_default();
        change(&mut entries);
        self.edit_all(topics, label, None, |topics| {
            let quest = topics
                .quests_mut()
                .entry(quest.to_owned())
                .or_insert(Quest {
                    title: None,
                    entries: Vec::new(),
                });
            quest.entries = entries;
        });
    }

    /// A new entry below the chosen one. Returns its key.
    pub(crate) fn add_entry(
        &mut self,
        topics: &mut Topics,
        keys: &Keys,
        quest: &str,
        text: &str,
    ) -> String {
        let all = files::quest_entries(topics);
        let taken = |key: &str| {
            let mut used = all.values().flatten();
            topics.journal().contains_key(key) || used.any(|it| it == key)
        };
        let key = keys.journal(taken);
        let chosen = self.entry.clone();
        let mut entries = all.get(quest).cloned().unwrap_or_default();
        let at = entries.iter().position(|it| Some(it) == chosen.as_ref());
        entries.insert(at.map_or(entries.len(), |at| at + 1), key.clone());
        let new = Text::new(&self.language, text);
        self.edit_all(topics, "New Entry", None, |topics| {
            let quest = topics.quests_mut().entry(quest.to_owned()).or_default();
            quest.entries = entries;
            topics.journal_mut().insert(key.clone(), new);
        });
        key
    }

    /// The text of an entry, or the text it has in another file.
    pub(crate) fn entry_text_ui(&mut self, ui: &mut Ui, topics: &mut Topics, catalog: &Catalog) {
        let Some(key) = self.entry.clone() else {
            ui.weak("Add an entry to begin");
            return;
        };
        let own = topics.journal().get(&key).cloned();
        if own.is_none()
            && let Some(text) = catalog.text(&self.language, &key)
        {
            ui.label(text);
            ui.weak("This text belongs to another file of the project");
            return;
        }
        let own = own.unwrap_or_default();
        let languages = self.languages();
        for language in &languages {
            if languages.len() > 1 {
                ui.weak(language);
            }
            let mut text = own.get(language).to_owned();
            let field = TextEdit::multiline(&mut text)
                .id(text_field(&key, language))
                .hint_text("What the journal says")
                .desired_rows(3)
                .desired_width(f32::INFINITY);
            let field = ui.add(field);
            self.focus_new(&field);
            if field.changed() {
                self.edit_all(topics, "Edit Journal", Some("journal"), |topics| {
                    let entry = topics.journal_mut().entry(key.clone()).or_default();
                    entry.set(language, text);
                });
            }
        }
    }

    /// Which answers write the entry, and what becomes of the quest then.
    pub(crate) fn entry_result_ui(&mut self, ui: &mut Ui, topics: &mut Topics, catalog: &Catalog) {
        let Some(key) = self.entry.clone() else {
            return;
        };
        let writers = self.writers(topics);
        let writers = writers.get(&key).cloned().unwrap_or_default();
        let mut target = None;
        let mut gone = None;
        let mut added = None;
        for id in &writers {
            ui.horizontal_wrapped(|ui| {
                let names = self.names(topics, catalog);
                let topic = topics.answer(id).map_or("", |(topic, _)| topic);
                let same = self.selection.main() == Some(id);
                let text = format!("{}: {}", names.topic(topic), names.answer(id));
                if ui.selectable_label(same, text).clicked() {
                    target = Some(id.clone());
                }
                let effects = topics.answer(id).map(|(_, answer)| &answer.effects);
                for effect in effects.into_iter().flatten() {
                    if matches!(EffectRow::parse(effect), Some(EffectRow::Status(..))) {
                        ui.weak(names.effect(effect));
                    }
                }
                let hint = "This answer does not write the entry any more";
                if ui.small_button("x").on_hover_text(hint).clicked() {
                    gone = Some(id.clone());
                }
            });
        }
        if writers.is_empty() {
            ui.weak("No answer writes it yet");
        }
        ui.horizontal(|ui| {
            let names = self.names(topics, catalog);
            let answers = topics.answers();
            let answers = answers.filter(|(_, answer)| !writers.contains(&answer.id));
            let known: Vec<(String, String)> = answers
                .map(|(topic, answer)| {
                    let text = names.answer(&answer.id);
                    (answer.id.clone(), format!("{}: {text}", names.topic(topic)))
                })
                .collect();
            let picked = crate::pick::Pick {
                salt: "topics-writer",
                current: None,
                blank: Some("+ Answer that writes it"),
                width: 190.0,
                free: false,
            }
            .show(ui, crate::when::choices(&known));
            added = picked.flatten();
        });
        let entry = || crate::links::Node::Entry(key.clone());
        if let Some(id) = target {
            let topic = topics.answer(&id).map(|(topic, _)| topic.to_owned());
            self.choose_topic(&topic.unwrap_or_default());
            self.selection.only(&id);
        }
        if let Some(id) = gone {
            let quoted = quoted(&key);
            self.edit_all(topics, "Remove Effect", None, |topics| {
                topics.edit_answer(&id, |answer| {
                    let same = |it: &String| it.contains(&quoted) && writes(it).is_some();
                    answer.effects.retain(|effect| !same(effect));
                });
            });
        }
        if let Some(id) = added {
            let answer = crate::links::Node::Answer(id.clone());
            self.link(topics, answer, crate::links::Pin::Writes, entry());
            let topic = topics.answer(&id).map(|(topic, _)| topic.to_owned());
            self.choose_topic(&topic.unwrap_or_default());
            self.selection.only(&id);
        }
    }

    pub(crate) fn entry_keys(&mut self, ui: &Ui, topics: &mut Topics, keys: &Keys) {
        let modifiers = ui.input(|input| input.modifiers);
        let pressed = |key| ui.input(|input| input.key_pressed(key));
        let step = i32::from(pressed(Key::ArrowDown)) - i32::from(pressed(Key::ArrowUp));
        let command = match step {
            1 if modifiers.alt => Some(Command::Move(MoveTo::Down)),
            -1 if modifiers.alt => Some(Command::Move(MoveTo::Up)),
            _ if pressed(Key::Insert) => Some(Command::New),
            _ if pressed(Key::Delete) => Some(Command::Delete),
            _ => None,
        };
        if let Some(command) = command {
            self.entry_command(topics, keys, command);
        } else if step != 0
            && let Some(quest) = &self.quest
        {
            let entries = files::quest_entries(topics)
                .remove(quest)
                .unwrap_or_default();
            let at = entries
                .iter()
                .position(|it| Some(it) == self.entry.as_ref());
            let next = at.map_or(0, |at| at.saturating_add_signed(step as isize));
            if let Some(key) = entries.get(next) {
                self.choose_entry(topics, key);
            }
        }
    }

    /// The place of the entry in the fields.
    pub(crate) fn entry_place(&self) -> Option<Place> {
        (self.section == Section::Journal || self.on_entry).then(|| Place {
            topic: Some(self.topic.clone()),
            answer: self.selection.main().map(str::to_owned),
            quest: self.quest.clone(),
            entry: self.entry.clone().filter(|_| self.on_entry),
        })
    }
}

/// Take an entry out of its quest, out of the texts and out of the answers.
fn forget(topics: &mut Topics, key: &str) {
    for quest in topics.quests_mut().values_mut() {
        quest.entries.retain(|entry| entry != key);
    }
    topics.journal_mut().remove(key);
    let writes_it = |effect: &String| writes(effect).is_some_and(|(_, written)| written == key);
    let answers = topics.answers();
    let answers = answers.filter(|(_, answer)| answer.effects.iter().any(writes_it));
    let ids: Vec<String> = answers.map(|(_, answer)| answer.id.clone()).collect();
    for id in ids {
        topics.edit_answer(&id, |answer| answer.effects.retain(|it| !writes_it(it)));
    }
}
