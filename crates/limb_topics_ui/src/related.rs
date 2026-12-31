//! The second window when it is about another kind of things than the first
//! list: every dialogue of an NPC, everybody who talks about a topic, journal
//! entries of either.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use egui::{Button, Label, RichText, ScrollArea, Ui};
use limb_gameplay::Fact;
use limb_topics::{Answer, Catalog, Kind, Target, Topics, Wanted, files};

use crate::{
    Editor, Focus, Request, Section, Version,
    layout::{Window, fold_button},
    links::{about, finishes, writes},
    tree::{Act, Builder, Line, Row, folded_person},
};

/// What is chosen in the first list.
#[derive(Clone, Debug, PartialEq)]
enum Subject {
    Topic(String),
    Person(String),
    Value(String, Fact),
    Quest(String),
}

/// What the rows depend on: also the language, because names are sorted, and
/// the number of folds.
pub type Related = (Key, Section, String, Version, u64);

#[derive(Clone, Debug, PartialEq)]
pub struct Key(Subject);

impl Subject {
    /// Every answer that belongs to it, with its topic.
    fn answers<'t>(&self, topics: &'t Topics, catalog: &Catalog) -> Vec<(&'t str, &'t Answer)> {
        let all = topics.answers();
        match self {
            Self::Topic(id) => all.filter(|(topic, _)| topic == id).collect(),
            Self::Person(id) => {
                let person = catalog.people.get(id);
                let said = |(topic, answer): &(&str, &Answer)| {
                    person.is_some_and(|it| it.could_say(topics.topic(topic), answer))
                };
                all.filter(said).collect()
            }
            Self::Value(property, value) => all
                .filter(|(_, answer)| {
                    let one = about(answer, property);
                    one.is_some_and(|(_, one)| !one.not && one.values.contains(value))
                })
                .collect(),
            Self::Quest(id) => {
                let entries = files::quest_entries(topics).remove(id).unwrap_or_default();
                all.filter(|(_, answer)| {
                    answer.effects.iter().any(|effect| {
                        writes(effect).is_some_and(|(_, key)| entries.contains(&key))
                            || finishes(effect).is_some_and(|quest| quest == *id)
                    })
                })
                .collect()
            }
        }
    }
}

impl Editor {
    fn subject(&self) -> Option<Subject> {
        match self.section {
            Section::Dialogue => Some(Subject::Topic(self.topic.clone())),
            Section::Journal => self.quest.clone().map(Subject::Quest),
            Section::People => match (&self.npc, &self.property, &self.value) {
                (Some(id), ..) => Some(Subject::Person(id.clone())),
                (None, Some(property), Some(value)) => {
                    Some(Subject::Value(property.clone(), value.clone()))
                }
                _ => None,
            },
        }
    }

    /// What the second window lists.
    pub(crate) fn inside(&self) -> Section {
        self.inside[self.section as usize]
    }

    pub(crate) fn show_inside(&mut self, inside: Section) {
        self.inside[self.section as usize] = inside;
        self.answer_tree.scroll = true;
        // Only a journal has entries to show.
        self.on_entry &= inside == Section::Journal;
    }

    /// Whether the second window lists what belongs to the chosen thing, and
    /// not the inside of it that can be put in order.
    pub(crate) fn is_related(&self) -> bool {
        self.section == Section::People || self.inside() != self.section
    }

    /// The names above the second window.
    pub(crate) fn inside_ui(&mut self, ui: &mut Ui) {
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            for section in Section::ALL {
                let button = Button::selectable(self.inside() == section, section.name());
                let hint = match section {
                    Section::Dialogue => "What is said",
                    Section::People => "Who says it",
                    Section::Journal => "What the journal gets",
                };
                if ui.add(button).on_hover_text(hint).clicked() {
                    self.show_inside(section);
                }
            }
            if fold_button(ui, "⏴") {
                self.windows.set(Window::Tree, false);
            }
        });
    }

    pub(crate) fn related_rows(&mut self, topics: &Topics, catalog: &Catalog) -> Arc<Vec<Row>> {
        let Some(subject) = self.subject() else {
            return Arc::default();
        };
        let version = self.version();
        let homes = self.answer_tree.homes(topics, version);
        let mut related = std::mem::take(&mut self.answer_tree.related);
        let (unfolded, folds) = self.answer_tree.unfolded();
        let inside = self.inside();
        let language = self.language.clone();
        let key = (Key(subject.clone()), inside, language, version, folds);
        let rows = related.get(key, || {
            let person = match &subject {
                Subject::Person(id) => catalog.people.get(id),
                _ => None,
            };
            let mut builder = Builder {
                topics,
                homes: &homes,
                unfolded,
                said: &|answer| person.is_none_or(|it| it.could_say(None, answer)),
                rows: Vec::new(),
            };
            let answers = subject.answers(topics, catalog);
            match inside {
                Section::Dialogue => {
                    // A person replies only to choices, and these show it.
                    let is_person = person.is_some();
                    for path in person.into_iter().flat_map(|it| &it.dialogues) {
                        builder.head(Line::File(path.clone()), 0);
                    }
                    let answers = answers.into_iter();
                    let answers = answers.filter(|(_, answer)| !(is_person && answer.reply));
                    self.dialogue_rows(&mut builder, catalog, answers.collect());
                    let others = self.others(topics, &subject);
                    if !others.is_empty() {
                        builder.head(Line::Head("Not said by them".to_owned()), 0);
                        self.dialogue_rows(&mut builder, catalog, others);
                    }
                }
                Section::Journal => journal_rows(&mut builder, &answers),
                Section::People => {
                    self.person_rows(&mut builder, catalog, &subject, &answers);
                }
            }
            builder.rows
        });
        self.answer_tree.related = related;
        rows
    }

    /// Answers for everybody but those with a value.
    fn others<'t>(&self, topics: &'t Topics, subject: &Subject) -> Vec<(&'t str, &'t Answer)> {
        let Subject::Value(property, value) = subject else {
            return Vec::new();
        };
        let not = |answer: &Answer| {
            let one = about(answer, property);
            one.is_some_and(|(_, one)| one.not && one.values.contains(value))
        };
        topics.answers().filter(|(_, it)| not(it)).collect()
    }

    /// Answers under the names of their topics, in the order of the first
    /// list.
    fn dialogue_rows(
        &self,
        builder: &mut Builder<'_>,
        catalog: &Catalog,
        answers: Vec<(&str, &Answer)>,
    ) {
        let names = self.names(builder.topics, catalog);
        let mut by_topic: BTreeMap<_, (&str, Vec<&Answer>)> = BTreeMap::new();
        for (id, answer) in answers {
            let kind = builder.topics.topic(id).map(|topic| topic.kind);
            let kind = match kind {
                Some(Kind::Greeting) => 0,
                Some(Kind::Topic) | None => 1,
                Some(Kind::Call) => 2,
            };
            let place = (kind, names.topic(id).to_lowercase(), id);
            let topic = by_topic.entry(place).or_insert((id, Vec::new()));
            topic.1.push(answer);
        }
        for (id, answers) in by_topic.into_values() {
            builder.head(Line::Topic(id.to_owned()), 0);
            for answer in answers {
                let number = number(builder.topics, id, answer);
                builder.answer(answer, number, 0, None);
            }
        }
    }

    /// Everybody who could say one of the answers.
    fn person_rows(
        &self,
        builder: &mut Builder<'_>,
        catalog: &Catalog,
        subject: &Subject,
        answers: &[(&str, &Answer)],
    ) {
        let topics = builder.topics;
        let wanted = answers.iter();
        let wanted: Vec<Wanted> = wanted
            .map(|(topic, answer)| Wanted::new(topics.topic(topic), answer))
            .collect();
        let mut people: Vec<_> = catalog
            .people
            .iter()
            .filter(|(_, person)| match subject {
                Subject::Value(property, value) => person.props.get(property) == Some(value),
                _ => true,
            })
            .map(|(id, person)| {
                let said = answers.iter().zip(&wanted);
                let said = said.filter(|(_, wanted)| person.says(wanted));
                let said: Vec<_> = said.map(|(place, _)| *place).collect();
                let name = catalog.person_name(&self.language, id);
                (name.to_lowercase(), id, said)
            })
            .filter(|(.., said)| !said.is_empty() || matches!(subject, Subject::Value(..)))
            .collect();
        people.sort_by(|a, b| (&a.0, a.1).cmp(&(&b.0, b.1)));
        for (_, id, said) in people {
            let open = builder.unfolded.contains(&folded_person(id));
            builder.head(Line::Person(id.clone(), said.len(), open), 0);
            for (topic, answer) in said.into_iter().filter(|_| open) {
                let number = number(builder.topics, topic, answer);
                builder.answer(answer, number, 1, None);
            }
        }
    }

    pub(crate) fn related_ui(&mut self, ui: &mut Ui, topics: &Topics, catalog: &Catalog) {
        if self.section == Section::People
            && self.inside() == Section::People
            && let Some(id) = self.npc.clone()
        {
            self.person_ui(ui, topics, catalog, &id);
            return;
        }
        let rows = self.related_rows(topics, catalog);
        if rows.is_empty() {
            ui.weak(match (self.inside(), self.section) {
                _ if self.subject().is_none() => "Choose something in the first list",
                (Section::Dialogue, Section::Journal) => "No answer writes into this quest yet",
                (Section::Dialogue, _) => "There is nothing they could say yet",
                (Section::People, _) => "Nobody in the scenes could say it",
                (Section::Journal, _) => "Nothing here writes into the journal",
            });
        }
        let mut act = Act::default();
        let salt = format!("{:?}{:?}", self.subject(), self.inside());
        self.tree_ui(ui, topics, catalog, (&salt, &rows), &mut act);
        if let Some((id, open)) = act.fold {
            self.answer_tree.fold(&id, open);
        }
        if let Some((id, _)) = act.clicked {
            self.choose_related(topics, &id);
        }
        if let Some(choice) = act.choice {
            self.choose_related(topics, &choice.0);
            self.select_choice(choice);
        }
        if let Some(target) = act.target {
            self.go_to_target(topics, &target);
        }
        match act.opened {
            Some(Line::Topic(id)) => {
                self.go_to_target(topics, &Target::Topic(id));
                self.show_inside(Section::Dialogue);
            }
            Some(Line::Quest(id)) => {
                self.choose_quest(topics, &id);
                self.show_inside(Section::Journal);
            }
            Some(Line::File(path)) => self.requests.push(Request::Open(path)),
            Some(Line::Person(id, ..)) => self.choose_person(topics, catalog, &id),
            Some(Line::Entry(key)) => {
                // Of all answers that write it the one below is meant.
                let entry = Line::Entry(key.clone());
                let at = rows.iter().position(|row| row.line == entry);
                let writer = at.and_then(|at| rows.get(at + 1)?.answer());
                if let Some(writer) = writer {
                    self.choose_related(topics, writer);
                }
                let quests = files::quest_entries(topics);
                let quest = quests.iter().find(|(_, entries)| entries.contains(&key));
                self.quest = quest.map(|(id, _)| id.clone());
                self.choose_entry(topics, &key);
            }
            _ => {}
        }
    }

    /// Fill the fields with an answer of any topic. The list stays in place.
    fn choose_related(&mut self, topics: &Topics, id: &str) {
        if let Some((topic, _)) = topics.answer(id) {
            self.choose_topic(topic);
            self.selection.only(id);
            self.on_entry = false;
            self.focus = Focus::Tree;
            self.answer_tree.scroll = false;
        }
    }

    pub(crate) fn related_keys(&mut self, step: i32, topics: &Topics, catalog: &Catalog) {
        if step == 0 {
            return;
        }
        let rows = self.related_rows(topics, catalog);
        // An answer that is listed twice would hold the keys in a circle.
        let mut seen = BTreeSet::new();
        let ids = rows.iter().filter_map(Row::answer);
        let ids: Vec<&str> = ids.filter(|id| seen.insert(*id)).collect();
        let at = ids.iter().position(|id| Some(*id) == self.selection.main());
        let next = at.map_or(0, |at| at.saturating_add_signed(step as isize));
        if let Some(id) = ids.get(next) {
            self.choose_related(topics, id);
            self.answer_tree.scroll = true;
        }
    }

    /// What an NPC is like and where they are.
    fn person_ui(&mut self, ui: &mut Ui, topics: &Topics, catalog: &Catalog, id: &str) {
        let Some(person) = catalog.people.get(id) else {
            return;
        };
        let mut chosen = None;
        ScrollArea::vertical()
            .id_salt("topics-person-props")
            .auto_shrink(false)
            .show(ui, |ui| {
                for (property, value) in &person.props {
                    ui.horizontal(|ui| {
                        ui.weak(property);
                        let text = self.names(topics, catalog).value(value);
                        let hint = "Everybody who is like that";
                        if ui.link(text).on_hover_text(hint).clicked() {
                            chosen = Some((property.clone(), value.clone()));
                        }
                    });
                }
                ui.add_space(6.0);
                ui.add(Label::new(RichText::new(&person.place).weak()).wrap());
                ui.weak("The scene or the prefab decides what they are like");
                ui.add_space(6.0);
                if ui.button("Talk").clicked() {
                    self.show_side(crate::Side::Talk);
                    self.start_talk(topics, catalog, Some(id.to_owned()));
                }
            });
        if let Some((property, value)) = chosen {
            self.choose_value(topics, &property, Some(value));
        }
    }
}

/// Entries under the titles of their quests, and below every entry the answers
/// that write it.
fn journal_rows(builder: &mut Builder<'_>, answers: &[(&str, &Answer)]) {
    let mut writers: BTreeMap<String, Vec<(&str, &Answer)>> = BTreeMap::new();
    // Answers can also end a quest without a word in the journal.
    let mut ends: BTreeMap<String, Vec<(&str, &Answer)>> = BTreeMap::new();
    for place in answers {
        let effects = &place.1.effects;
        let written: Vec<_> = effects.iter().filter_map(|it| writes(it)).collect();
        for quest in effects.iter().filter_map(|it| finishes(it)) {
            if !written.iter().any(|(group, _)| *group == quest) {
                ends.entry(quest).or_default().push(*place);
            }
        }
        for (_, key) in written {
            writers.entry(key).or_default().push(*place);
        }
    }
    let topics = builder.topics;
    let put = |builder: &mut Builder<'_>, places: Vec<(&str, &Answer)>| {
        for (topic, answer) in places {
            builder.answer(answer, number(topics, topic, answer), 1, None);
        }
    };
    for (quest, entries) in files::quest_entries(topics) {
        let ends = ends.remove(&quest);
        if ends.is_none() && !entries.iter().any(|it| writers.contains_key(it)) {
            continue;
        }
        builder.head(Line::Quest(quest), 0);
        for entry in entries {
            if let Some(places) = writers.remove(&entry) {
                builder.head(Line::Entry(entry), 0);
                put(builder, places);
            }
        }
        put(builder, ends.unwrap_or_default());
    }
}

/// The place of an answer in the list that its number counts.
fn number(topics: &Topics, topic: &str, answer: &Answer) -> usize {
    let answers = topics.topic(topic).into_iter().flat_map(|it| &it.answers);
    let mut same = answers.filter(|it| it.reply == answer.reply);
    same.position(|it| it.id == answer.id).unwrap_or_default()
}
