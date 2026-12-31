//! The first list with NPCs, and with what they can be: races, guilds, trades.

use egui::{Button, Label, RichText, ScrollArea, TextEdit, Ui};
use limb_gameplay::Fact;
use limb_topics::{Catalog, Kind, Topics};

use crate::{Editor, Focus, Section, links::about, naming::What, tree::Selection};

#[derive(Clone)]
enum Row {
    Head(String),
    /// The ID and the name.
    Person(String, String),
    /// A property, its value and how that reads.
    Value(String, Fact, String),
}

impl Editor {
    pub(crate) fn choose_value(&mut self, topics: &Topics, property: &str, value: Option<Fact>) {
        self.section = Section::People;
        self.on_entry = false;
        self.history.close();
        self.npc = None;
        self.property = Some(property.to_owned());
        self.value = value;
        // The fields show the first answer for them.
        let Some(value) = &self.value else {
            return;
        };
        let asks = |answer: &limb_topics::Answer| {
            let one = about(answer, property);
            one.is_some_and(|(_, one)| !one.not && one.values.contains(value))
        };
        if self.answer(topics).is_some_and(asks) {
            return;
        }
        let first = topics.answers().find(|(_, answer)| asks(answer));
        self.selection = Selection::default();
        if let Some((topic, answer)) = first {
            self.choose_topic(topic);
            self.selection.only(&answer.id);
        }
    }

    /// Show somebody and what they can say.
    pub(crate) fn choose_person(&mut self, topics: &Topics, catalog: &Catalog, id: &str) {
        self.section = Section::People;
        self.on_entry = false;
        self.history.close();
        (self.property, self.value) = (None, None);
        self.npc = Some(id.to_owned());
        let Some(person) = catalog.people.get(id) else {
            return;
        };
        // The fields show the first thing they say.
        let topic = topics.topic(&self.topic);
        if self
            .answer(topics)
            .is_some_and(|answer| person.could_say(topic, answer))
        {
            return;
        }
        self.selection = Selection::default();
        let greeting = topics.of(Kind::Greeting);
        let all = greeting
            .chain(topics.of(Kind::Topic))
            .chain(topics.of(Kind::Call));
        let mut said = all.filter_map(|(id, topic)| {
            let mut answers = topic.answers.iter();
            let found = answers.find(|it| !it.reply && person.could_say(Some(topic), it))?;
            Some((id, found))
        });
        if let Some((topic, answer)) = said.next() {
            self.choose_topic(topic);
            self.selection.only(&answer.id);
        }
    }

    /// Everybody by name, and then the properties with their values.
    fn people_rows(&self, topics: &Topics, catalog: &Catalog) -> Vec<Row> {
        let query = self.topic_list.query.trim().to_lowercase();
        let fits = |text: &str| query.is_empty() || text.to_lowercase().contains(&query);
        let name = |id: &str| catalog.person_name(&self.language, id).to_owned();
        let people = catalog.people.keys();
        let people = people.map(|id| (name(id), id.clone()));
        let people = people.filter(|(name, id)| fits(name) || fits(id));
        let mut people: Vec<(String, String)> = people.collect();
        people.sort_by_cached_key(|(name, id)| (name.to_lowercase(), id.clone()));
        let mut rows = Vec::new();
        if !people.is_empty() {
            rows.push(Row::Head("NPC".to_owned()));
        }
        rows.extend(people.into_iter().map(|(name, id)| Row::Person(id, name)));
        let names = self.names(topics, catalog);
        for (property, values) in catalog.speakers(topics) {
            // A name is a person, and these are above.
            if property == "name" {
                continue;
            }
            // Health and pace are numbers, and nobody is looked for by them.
            let texts = values.iter().any(|it| matches!(it, Fact::String(_)));
            if !texts && !values.is_empty() {
                continue;
            }
            let values = values.into_iter().map(|value| (names.value(&value), value));
            let values: Vec<(String, Fact)> = values.filter(|(name, _)| fits(name)).collect();
            if values.is_empty() && !fits(&property) {
                continue;
            }
            rows.push(Row::Head(property.clone()));
            for (name, value) in values {
                rows.push(Row::Value(property.clone(), value, name));
            }
        }
        rows
    }

    /// Whether the chosen property has something only this file declares.
    fn own_value(&self, topics: &Topics) -> bool {
        let property = self.property.as_ref();
        let own = property.and_then(|property| topics.speakers().get(property));
        own.is_some_and(|own| match &self.value {
            Some(Fact::String(value)) => own.contains(value),
            Some(_) => false,
            None => own.is_empty(),
        })
    }

    pub(crate) fn people_list_ui(&mut self, ui: &mut Ui, topics: &mut Topics, catalog: &Catalog) {
        ui.horizontal(|ui| {
            ui.menu_button("+", |ui| {
                let hint = "Something people differ by: a race, a guild, a trade";
                if ui.button("Property").on_hover_text(hint).clicked() {
                    self.start_naming(What::Property);
                    ui.close();
                }
                let properties = catalog.speakers(topics).into_keys();
                for property in properties.filter(|it| it != "name") {
                    if ui.button(format!("Value of {property}")).clicked() {
                        self.choose_value(topics, &property, None);
                        self.start_naming(What::Value(property));
                        ui.close();
                    }
                }
            });
            let own = self.own_value(topics);
            let button = ui.add_enabled(own, Button::new("Delete"));
            let hint = "The value leaves the lists. Conditions stay as they are";
            if button.on_hover_text(hint).clicked() {
                self.delete_value(topics);
            }
            ui.add(
                TextEdit::singleline(&mut self.topic_list.query)
                    .hint_text("Filter")
                    .desired_width(f32::INFINITY),
            );
        });
        if catalog.people.is_empty() {
            ui.weak("People are entities whose script has a property \"name\"");
        }
        let rows = self.people_rows(topics, catalog);
        let height = ui.spacing().interact_size.y - 2.0;
        let step = height + ui.spacing().item_spacing.y;
        let mut area = ScrollArea::vertical()
            .id_salt("topics-npc")
            .auto_shrink(false);
        if std::mem::take(&mut self.topic_list.scroll)
            && let Some(row) = rows.iter().position(|row| self.has_chosen(row))
        {
            let top = row as f32 * step - ui.available_height() / 2.0;
            area = area.vertical_scroll_offset(top.max(0.0));
        }
        let mut chosen = None;
        area.show_rows(ui, height, rows.len(), |ui, range| {
            for row in &rows[range] {
                let (text, hint) = match row {
                    Row::Head(text) => {
                        ui.horizontal(|ui| {
                            ui.set_height(height);
                            ui.add(Label::new(RichText::new(text).small().weak()));
                        });
                        continue;
                    }
                    Row::Person(id, name) => (name, id),
                    Row::Value(property, _, name) => (name, property),
                };
                let button = Button::selectable(self.has_chosen(row), text).truncate();
                let button = button.min_size([ui.available_width(), height].into());
                if ui.add(button).on_hover_text(hint).clicked() {
                    chosen = Some(row.clone());
                }
            }
        });
        if let Some(row) = chosen {
            self.focus = Focus::List;
            self.choose_row(topics, catalog, row);
        }
    }

    fn has_chosen(&self, row: &Row) -> bool {
        match row {
            Row::Head(_) => false,
            Row::Person(id, _) => self.npc.as_ref() == Some(id),
            Row::Value(property, value, _) => {
                self.property.as_ref() == Some(property) && self.value.as_ref() == Some(value)
            }
        }
    }

    fn choose_row(&mut self, topics: &Topics, catalog: &Catalog, row: Row) {
        match row {
            Row::Head(_) => {}
            Row::Person(id, _) => self.choose_person(topics, catalog, &id),
            Row::Value(property, value, _) => self.choose_value(topics, &property, Some(value)),
        }
    }

    fn delete_value(&mut self, topics: &mut Topics) {
        let property = self.property.clone().unwrap_or_default();
        let value = self.value.take();
        self.edit_all(topics, "Delete Value", None, |topics| {
            let all = topics.speakers_mut();
            if let (Some(values), Some(Fact::String(value))) = (all.get_mut(&property), &value) {
                values.remove(value);
            }
            all.retain(|_, values| !values.is_empty());
        });
    }

    /// Up and down in the first list.
    pub(crate) fn people_keys(&mut self, step: i32, topics: &Topics, catalog: &Catalog) {
        if step == 0 {
            return;
        }
        let mut rows = self.people_rows(topics, catalog);
        rows.retain(|row| !matches!(row, Row::Head(_)));
        let at = rows.iter().position(|row| self.has_chosen(row));
        let next = at.map_or(0, |at| at.saturating_add_signed(step as isize));
        if next < rows.len() {
            self.choose_row(topics, catalog, rows.swap_remove(next));
            self.topic_list.scroll = true;
        }
    }

    pub(crate) fn people_head_ui(&mut self, ui: &mut Ui, topics: &Topics, catalog: &Catalog) {
        ui.horizontal(|ui| {
            if let Some(id) = &self.npc {
                let name = catalog.person_name(&self.language, id);
                ui.heading(name);
                if name != id {
                    ui.weak(id);
                }
                return;
            }
            let value = self.value.as_ref();
            let value = value.map(|value| self.names(topics, catalog).value(value));
            ui.heading(value.unwrap_or_else(|| "NPC".to_owned()));
            ui.weak(self.property.as_deref().unwrap_or_default());
        });
    }
}
