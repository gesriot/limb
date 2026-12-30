//! The names above the first list. A click opens a menu with everything of
//! this kind, and a way to add more.

use egui::{Button, ScrollArea, Ui, containers::menu::MenuButton};
use limb_gameplay::Fact;
use limb_topics::{Catalog, Keys, Topics};

use crate::{
    Editor, Request,
    layout::{Window, fold_button},
    naming::What,
};

/// What a list is about. The first window lists everything of one kind, the
/// second one whatever of another kind belongs to the chosen thing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Section {
    #[default]
    Dialogue,
    /// Persons, and what they can be: races, guilds, trades.
    People,
    Journal,
}

impl Section {
    pub const ALL: [Self; 3] = [Self::Dialogue, Self::People, Self::Journal];

    pub fn name(self) -> &'static str {
        match self {
            Self::Dialogue => "Dialogue",
            Self::Journal => "Journal",
            Self::People => "NPC",
        }
    }
}

impl Editor {
    pub(crate) fn sections_ui(
        &mut self,
        ui: &mut Ui,
        topics: &Topics,
        catalog: &Catalog,
        keys: &Keys,
    ) {
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            for section in Section::ALL {
                let button = Button::selectable(self.section == section, section.name());
                let (response, _) = MenuButton::from_button(button).ui(ui, |ui| {
                    ScrollArea::vertical()
                        .max_height(420.0)
                        .show(ui, |ui| match section {
                            Section::Dialogue => self.dialogue_menu(ui, catalog, keys),
                            Section::Journal => self.journal_menu(ui, topics, catalog),
                            Section::People => self.speakers_menu(ui, topics, catalog),
                        });
                });
                if response.clicked() {
                    self.enter(section, topics, catalog);
                }
            }
            if fold_button(ui, "⏴") {
                self.windows.set(Window::List, false);
            }
        });
        ui.add_space(2.0);
    }

    fn dialogue_menu(&mut self, ui: &mut Ui, catalog: &Catalog, keys: &Keys) {
        for path in &catalog.topics {
            let same = path.parse().is_ok_and(|it| Keys::new(&it) == *keys);
            if ui.selectable_label(same, path).clicked() && !same {
                self.requests.push(Request::Open(path.clone()));
            }
        }
        ui.separator();
        self.new_item(ui, "+ New dialogue", What::Dialogue);
    }

    fn journal_menu(&mut self, ui: &mut Ui, topics: &Topics, catalog: &Catalog) {
        for (id, title) in self.quests(topics, catalog) {
            let same = self.quest.as_ref() == Some(&id);
            if ui.selectable_label(same, title).clicked() {
                self.choose_quest(topics, &id);
            }
        }
        ui.separator();
        self.new_item(ui, "+ New quest", What::Quest);
    }

    fn speakers_menu(&mut self, ui: &mut Ui, topics: &Topics, catalog: &Catalog) {
        for (property, values) in catalog.speakers(topics) {
            let menu = ui.menu_button(&property, |ui| {
                for value in &values {
                    let same = self.property.as_ref() == Some(&property)
                        && self.value.as_ref() == Some(value);
                    let name = self.names(topics, catalog).value(value);
                    if ui.selectable_label(same, name).clicked() {
                        self.choose_value(topics, &property, Some(value.clone()));
                    }
                }
                ui.separator();
                let hint = "A value somebody can have";
                if ui.button("+ New value").on_hover_text(hint).clicked() {
                    self.choose_value(topics, &property, None);
                    self.start_naming(What::Value(property.clone()));
                }
            });
            if menu.response.clicked() {
                self.choose_value(topics, &property, None);
            }
        }
        ui.separator();
        self.new_item(ui, "+ New property", What::Property);
    }

    fn new_item(&mut self, ui: &mut Ui, text: &str, what: What) {
        if ui.button(text).clicked() {
            self.start_naming(what);
            ui.close();
        }
    }

    /// Show a section, with something chosen in it.
    pub(crate) fn enter(&mut self, section: Section, topics: &Topics, catalog: &Catalog) {
        self.section = section;
        self.naming = None;
        self.on_entry = false;
        match section {
            Section::Dialogue => {}
            Section::Journal => {
                let first = || self.quests(topics, catalog).into_iter().next();
                if let Some(id) = self.quest.clone().or_else(|| Some(first()?.0)) {
                    self.choose_quest(topics, &id);
                }
            }
            Section::People => {
                if self.npc.is_some() || self.property.is_some() {
                    return;
                }
                if let Some(id) = catalog.people.keys().next() {
                    self.choose_person(topics, catalog, id);
                } else {
                    let all = catalog.speakers(topics);
                    // A name tells one person from another, so it comes last.
                    let first = all.keys().find(|it| *it != "name").or(all.keys().next());
                    if let Some(property) = first {
                        let value: Option<Fact> = all[property].first().cloned();
                        self.choose_value(topics, &property.clone(), value);
                    }
                }
            }
        }
    }
}
