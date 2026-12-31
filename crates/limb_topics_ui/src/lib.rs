//! The topics editor as an egui panel. It draws into any [`egui::Ui`], so it
//! works in a program of its own and as a tab of the engine's editor.
//!
//! The host owns the [`Topics`] and the [`Catalog`], calls [`Editor::show`]
//! every frame and carries out the [`Request`]s that need its files or sound.

mod cache;
mod describe;
mod fields;
mod find;
mod graph;
mod journal;
mod layout;
mod links;
mod naming;
mod people;
mod pick;
mod problems;
mod related;
mod sections;
mod speakers;
mod talk;
mod then;
mod topics;
mod tree;
mod wheel;
mod when;

use std::{collections::BTreeSet, sync::Arc};

use egui::{Color32, Ui};
use limb_gameplay::Fact;
use limb_topics::{
    Answer, Catalog, GREETING, History, Keys, Linker, Place, Problem, Severity, Topics, Wanted,
    check, files,
};

use cache::Cached;
use describe::Names;
use layout::{Window, Windows};
use sections::Section;
use tree::Selection;
pub use wheel::Wheel;

/// Something only the host can do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Request {
    /// Play a sound of the assets.
    Play(String),
    /// Edit another file of the project: topics or a dialogue graph.
    Open(String),
    /// Begin a file with this name.
    New(String),
}

/// Values worked out from the content hold while this stays the same.
type Version = (u64, u64);

/// Which list the keys work on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Focus {
    List,
    #[default]
    Tree,
}

/// What the right side shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Side {
    #[default]
    People,
    Talk,
    Problems,
    Find,
}

impl Side {
    const ALL: [Self; 4] = [Self::People, Self::Talk, Self::Problems, Self::Find];

    fn name(self, mistakes: usize) -> String {
        match self {
            Self::People => "Said by".to_owned(),
            Self::Talk => "Talk".to_owned(),
            Self::Problems if mistakes > 0 => format!("Problems {mistakes}"),
            Self::Problems => "Problems".to_owned(),
            Self::Find => "Find".to_owned(),
        }
    }
}

/// The state of the panel. It holds nothing that has to be saved.
pub struct Editor {
    history: History,
    windows: Windows,
    section: Section,
    /// What the second window lists, for every kind of the first one.
    inside: [Section; 3],
    topic: String,
    selection: Selection,
    quest: Option<String>,
    /// The journal entry by its key.
    entry: Option<String>,
    /// The fields show the entry, not an answer.
    on_entry: bool,
    /// An NPC, or a property of them and one of its values.
    npc: Option<String>,
    property: Option<String>,
    value: Option<Fact>,
    naming: Option<naming::Naming>,
    focus: Focus,
    /// Only answers this person can say are shown.
    person: Option<String>,
    language: String,
    /// The language next to it, for translating.
    second: Option<String>,
    side: Side,
    topic_list: topics::TopicList,
    answer_tree: tree::AnswerTree,
    graph: graph::Graph,
    /// Scroll the result or the conditions to a place, once.
    result_offset: Option<f32>,
    /// Bring the selected choice into view in the result, once.
    show_choice: bool,
    conditions_offset: Option<f32>,
    /// The field of something that was just added. It gets the keys.
    new_field: Option<egui::Id>,
    find: find::Find,
    talk: talk::Talk,
    /// Missing translations are many, so they are shown on request.
    translations: bool,
    /// Why the last command was refused.
    refusal: Option<&'static str>,
    /// Counts what the host changes.
    outside: u64,
    focused: Option<egui::Id>,
    problems: Cached<Version, Vec<Problem>>,
    linkers: [Cached<(String, Version), Linker>; 2],
    said_by: Cached<(String, Option<String>, Version), Vec<String>>,
    writers: Cached<Version, journal::Writers>,
    requests: Vec<Request>,
}

impl Default for Editor {
    fn default() -> Self {
        Self {
            history: History::default(),
            windows: Windows::default(),
            section: Section::default(),
            inside: [Section::Dialogue, Section::Dialogue, Section::Journal],
            topic: GREETING.to_owned(),
            selection: Selection::default(),
            quest: None,
            entry: None,
            on_entry: false,
            npc: None,
            property: None,
            value: None,
            naming: None,
            focus: Focus::default(),
            person: None,
            language: String::new(),
            second: None,
            side: Side::default(),
            topic_list: topics::TopicList::default(),
            answer_tree: tree::AnswerTree::default(),
            graph: graph::Graph::default(),
            result_offset: None,
            show_choice: false,
            conditions_offset: None,
            new_field: None,
            find: find::Find::default(),
            talk: talk::Talk::default(),
            translations: false,
            refusal: None,
            outside: 0,
            focused: None,
            problems: Cached::default(),
            linkers: Default::default(),
            said_by: Cached::default(),
            writers: Cached::default(),
            requests: Vec::new(),
        }
    }
}

impl Editor {
    /// Draw the panel and carry out what the user does in it. Only a
    /// `focused` panel takes keys that are not for one of its fields.
    pub fn show(
        &mut self,
        ui: &mut Ui,
        topics: &mut Topics,
        catalog: &Catalog,
        keys: &Keys,
        focused: bool,
    ) -> Vec<Request> {
        self.settle(topics, catalog);
        // Whoever goes to another field has finished with this one.
        let field = ui.memory(|memory| memory.focused());
        if field != self.focused || ui.input(|input| input.pointer.any_pressed()) {
            self.focused = field;
            self.history.close();
        }
        self.windows_ui(ui, topics, catalog, keys);
        if focused {
            self.keys(ui, topics, catalog, keys);
        }
        std::mem::take(&mut self.requests)
    }

    fn side_ui(&mut self, ui: &mut Ui, topics: &mut Topics, catalog: &Catalog) {
        let mistakes = self.mistakes(topics, catalog);
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            for side in Side::ALL {
                let same = self.side == side;
                if ui.selectable_label(same, side.name(mistakes)).clicked() {
                    self.open_side(side, topics, catalog);
                }
            }
            if layout::fold_button(ui, "⏵") {
                self.windows.set(Window::Side, false);
            }
        });
        ui.separator();
        match self.side {
            Side::People => self.people_ui(ui, topics, catalog),
            Side::Talk => self.talk_ui(ui, topics, catalog),
            Side::Problems => self.problems_ui(ui, topics, catalog),
            Side::Find => self.find_ui(ui, topics),
        }
    }

    fn open_side(&mut self, side: Side, topics: &Topics, catalog: &Catalog) {
        match side {
            Side::Talk => self.show_talk(topics, catalog),
            Side::Find => self.show_find(),
            side => self.show_side(side),
        }
    }

    fn show_side(&mut self, side: Side) {
        self.side = side;
        self.windows.set(Window::Side, true);
    }

    /// Tell that the content or the catalog was changed from outside. For
    /// another file make a new editor.
    pub fn refresh(&mut self) {
        self.outside += 1;
        self.history.close();
    }

    fn version(&self) -> Version {
        (self.history.version(), self.outside)
    }

    pub fn undo_label(&self) -> Option<&'static str> {
        self.history.undo_label()
    }

    pub fn redo_label(&self) -> Option<&'static str> {
        self.history.redo_label()
    }

    pub fn undo(&mut self, topics: &mut Topics) {
        if let Some(place) = self.history.undo(topics) {
            self.return_to(topics, &place);
        }
    }

    pub fn redo(&mut self, topics: &mut Topics) {
        if let Some(place) = self.history.redo(topics) {
            self.return_to(topics, &place);
        }
    }

    /// Show where a step happened. NPCs have answers of every topic, and
    /// journal entries can be listed for anything, so there is no need to
    /// leave these lists.
    fn return_to(&mut self, topics: &Topics, place: &Place) {
        let (section, inside) = (self.section, self.inside);
        let entries = place.quest.is_some() && self.inside() == Section::Journal;
        self.go_to(topics, place);
        if section == Section::People || entries {
            (self.section, self.inside) = (section, inside);
        }
    }

    /// Show a topic and an answer, or a journal entry, wherever they are.
    pub fn go_to(&mut self, topics: &Topics, place: &Place) {
        if let Some(topic) = place.topic.as_ref().and_then(|id| topics.topic(id)) {
            self.section = Section::Dialogue;
            self.show_inside(Section::Dialogue);
            self.on_entry = false;
            self.choose_topic(place.topic.as_deref().unwrap_or(GREETING));
            self.topic_list.show_chosen();
            if let Some(answer) = &place.answer
                && topic.answers.iter().any(|it| it.id == *answer)
            {
                self.select(topics, Some(answer.clone()));
                // The person could hide the place.
                self.person = None;
            } else if place.answer.is_none() {
                self.selection = Selection::default();
            }
            self.answer_tree.scroll = true;
        }
        if let Some(quest) = &place.quest {
            self.choose_quest(topics, quest);
            self.show_inside(Section::Journal);
            match &place.entry {
                Some(entry) => self.choose_entry(topics, entry),
                None => self.on_entry = self.selection.main().is_none(),
            }
        }
    }

    /// The selected topic and answer, or journal entry.
    pub fn place(&self) -> Place {
        self.entry_place().unwrap_or_else(|| Place {
            topic: Some(self.topic.clone()),
            answer: self.selection.main().map(str::to_owned),
            ..Place::default()
        })
    }

    pub fn show_find(&mut self) {
        self.show_side(Side::Find);
        self.find.start();
    }

    pub fn show_problems(&mut self) {
        self.show_side(Side::Problems);
    }

    /// Talk with whoever the user looks at.
    pub fn show_talk(&mut self, topics: &Topics, catalog: &Catalog) {
        self.show_side(Side::Talk);
        let person = self.person.clone().or_else(|| {
            let wanted = self.wanted(topics);
            let mut people = catalog.people.iter();
            let found = people.find(|(_, person)| wanted.iter().any(|it| person.says(it)));
            found.map(|(id, _)| id.clone())
        });
        self.start_talk(topics, catalog, person);
    }

    fn choose_topic(&mut self, id: &str) {
        if self.topic != id {
            id.clone_into(&mut self.topic);
            self.selection = Selection::default();
            self.history.close();
            self.refusal = None;
            self.answer_tree.scroll = true;
        }
    }

    /// Select the topic itself and none of its answers.
    fn turn_to_topic(&mut self, id: &str) {
        self.choose_topic(id);
        self.selection = Selection::default();
        self.on_entry = false;
        self.refusal = None;
    }

    /// Whether the fields show the topic itself.
    fn on_topic(&self) -> bool {
        self.section == Section::Dialogue && !self.on_entry && self.selection.main().is_none()
    }

    /// Who the fields are about: the people of the answer, or of every answer
    /// of the topic.
    fn wanted(&self, topics: &Topics) -> Vec<Wanted> {
        let topic = topics.topic(&self.topic);
        let answers = match self.on_topic() {
            true => topic.map_or(Vec::new(), |topic| topic.answers.iter().collect()),
            false => self.answer(topics).into_iter().collect(),
        };
        let answers = answers.into_iter();
        answers.map(|answer| Wanted::new(topic, answer)).collect()
    }

    /// The name of whatever is chosen in the first list.
    fn title(&self, topics: &Topics, catalog: &Catalog) -> String {
        let names = self.names(topics, catalog);
        let title = match self.section {
            Section::Dialogue => Some(names.topic(&self.topic).to_owned()),
            Section::Journal => {
                let quests = self.quests(topics, catalog).into_iter();
                let mut quests = quests.filter(|(id, _)| Some(id) == self.quest.as_ref());
                quests.next().map(|(_, title)| title)
            }
            Section::People => match (&self.npc, &self.value) {
                (Some(id), _) => Some(catalog.person_name(&self.language, id).to_owned()),
                (None, value) => value.as_ref().map(|value| names.value(value)),
            },
        };
        title.unwrap_or_else(|| self.section.name().to_owned())
    }

    /// The answer in the fields.
    fn answer<'d>(&self, topics: &'d Topics) -> Option<&'d Answer> {
        let topic = topics.topic(&self.topic)?;
        let id = self.selection.main()?;
        topic.answers.iter().find(|answer| answer.id == id)
    }

    /// Change the answer in the fields. `field` joins the letters of one
    /// field into one step of undo.
    fn edit(
        &mut self,
        topics: &mut Topics,
        label: &'static str,
        field: Option<&'static str>,
        change: impl FnOnce(&mut Answer),
    ) {
        if let Some(id) = self.selection.main().map(str::to_owned) {
            self.edit_all(topics, label, field, |topics| {
                topics.edit_answer(&id, change);
            });
        }
    }

    /// Whatever was just added can be typed at once.
    fn focus_new(&mut self, field: &egui::Response) {
        if self.new_field == Some(field.id) {
            field.request_focus();
            field.scroll_to_me(None);
            self.new_field = None;
        }
    }

    fn edit_all<R>(
        &mut self,
        topics: &mut Topics,
        label: &'static str,
        field: Option<&'static str>,
        change: impl FnOnce(&mut Topics) -> R,
    ) -> R {
        let place = self.place();
        self.history.edit(topics, label, place, field, change)
    }

    /// The selection can point at something an undo or a new file took away.
    fn settle(&mut self, topics: &Topics, catalog: &Catalog) {
        if !catalog.languages.contains(&self.language) {
            catalog.default_language().clone_into(&mut self.language);
        }
        if self.second.as_ref() == Some(&self.language)
            || self
                .second
                .as_ref()
                .is_some_and(|it| !catalog.languages.contains(it))
        {
            self.second = None;
        }
        if topics.topic(&self.topic).is_none() {
            self.choose_topic(GREETING);
        }
        let known: BTreeSet<&str> = topics
            .topic(&self.topic)
            .into_iter()
            .flat_map(|topic| &topic.answers)
            .map(|answer| answer.id.as_str())
            .collect();
        self.selection.retain(|id| known.contains(id));
        if self.selection.choice().is_some_and(|(answer, choice)| {
            let answer = topics.answer(&answer);
            answer.is_none_or(|(_, answer)| answer.choice(&choice).is_none())
        }) {
            self.selection.leave_choice();
        }
        self.answer_tree.enter(&self.topic, topics);
        self.settle_journal(topics, catalog);
    }

    fn settle_journal(&mut self, topics: &Topics, catalog: &Catalog) {
        let npc = self.npc.take();
        self.npc = npc.filter(|id| catalog.people.contains_key(id));
        let quests = self.quests(topics, catalog);
        let quest = self.quest.take();
        self.quest = quest.filter(|quest| quests.iter().any(|(id, _)| id == quest));
        let entries = files::quest_entries(topics);
        let entry = self.entry.take();
        self.entry = entry.filter(|entry| entries.values().flatten().any(|it| it == entry));
        if self.section != Section::Journal {
            self.on_entry &= self.entry.is_some();
            return;
        }
        if self.quest.is_none()
            && let Some((first, _)) = quests.first()
        {
            self.choose_quest(topics, first);
        }
        self.on_entry |= self.selection.main().is_none() && self.inside() == Section::Journal;
    }

    fn problems(&mut self, topics: &Topics, catalog: &Catalog) -> Arc<Vec<Problem>> {
        let version = self.version();
        self.problems.get(version, || check(topics, catalog))
    }

    /// Links in the main language, or in the one next to it.
    fn linker(&mut self, topics: &Topics, language: &str) -> Arc<Linker> {
        let key = (language.to_owned(), self.version());
        let place = usize::from(language != self.language);
        self.linkers[place].get(key, || Linker::new(topics, language))
    }

    fn names<'a>(&'a self, topics: &'a Topics, catalog: &'a Catalog) -> Names<'a> {
        Names {
            topics,
            catalog,
            language: &self.language,
        }
    }
}

/// Colors that both themes can read.
fn error_color(ui: &Ui) -> Color32 {
    ui.visuals().error_fg_color
}

/// Fields keep their IDs wherever they are drawn.
fn text_field(id: &str, language: &str) -> egui::Id {
    egui::Id::new(("topics-text", id, language))
}

fn warning_color(ui: &Ui) -> Color32 {
    ui.visuals().warn_fg_color
}

fn severity_color(ui: &Ui, severity: Severity) -> Color32 {
    match severity {
        Severity::Error => error_color(ui),
        Severity::Warning => warning_color(ui),
        Severity::Translation => ui.visuals().weak_text_color(),
    }
}

/// The three parts of an answer: who says it, when, and what then.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Part {
    Who,
    When,
    Then,
}

impl Part {
    fn color(self, ui: &Ui) -> Color32 {
        let (dark, light) = match self {
            Self::Who => ([126, 176, 232], [24, 88, 160]),
            Self::When => ([222, 184, 110], [140, 92, 10]),
            Self::Then => ([134, 200, 140], [32, 110, 44]),
        };
        let [red, green, blue] = if ui.visuals().dark_mode { dark } else { light };
        Color32::from_rgb(red, green, blue)
    }
}

#[cfg(test)]
mod tests;
