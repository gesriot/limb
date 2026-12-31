//! Who could say the chosen answer.

use egui::{Button, ScrollArea, Ui};
use limb_gameplay::Fact;
use limb_topics::{Catalog, Topics};

use crate::Editor;

impl Editor {
    pub(crate) fn people_ui(&mut self, ui: &mut Ui, topics: &Topics, catalog: &Catalog) {
        let main = self.selection.main().map(str::to_owned);
        if main.is_none() && !self.on_topic() {
            ui.weak("Choose an answer to see who could say it");
            return;
        }
        let key = (self.topic.clone(), main, self.version());
        let mut said_by = std::mem::take(&mut self.said_by);
        let people = said_by.get(key, || {
            let wanted = self.wanted(topics);
            let people = catalog.people.iter();
            people
                .filter(|(_, person)| wanted.iter().any(|it| person.says(it)))
                .map(|(id, _)| id.clone())
                .collect()
        });
        self.said_by = said_by;
        ui.weak(format!("{} of {}", people.len(), catalog.people.len()));
        if catalog.people.is_empty() {
            ui.weak("People are entities whose script has a property \"name\"");
        } else if people.is_empty() {
            ui.weak("Nobody in the scenes is like that");
        }
        let height = ui.spacing().interact_size.y;
        let mut talk = None;
        ScrollArea::vertical()
            .id_salt("topics-people")
            .auto_shrink(false)
            .show_rows(ui, height, people.len(), |ui, rows| {
                for id in &people[rows] {
                    let Some(person) = catalog.people.get(id) else {
                        continue;
                    };
                    let name = catalog.person_name(&self.language, id);
                    let props = person.props.iter().filter(|(prop, _)| *prop != "name");
                    let props: Vec<String> = props
                        .map(|(prop, value)| match value {
                            Fact::String(text) => text.clone(),
                            Fact::Bool(value) => format!("{prop}: {value}"),
                            Fact::Number(value) => format!("{prop}: {value}"),
                        })
                        .collect();
                    ui.horizontal(|ui| {
                        let looks = self.person.as_ref() == Some(id);
                        let hint = format!("{id}, {}", person.place);
                        let label = ui.add(Button::selectable(looks, name));
                        if label.on_hover_text(hint).clicked() {
                            let person = (!looks).then(|| id.clone());
                            self.look_as(person);
                        }
                        if ui.small_button("Talk").clicked() {
                            talk = Some(id.clone());
                        }
                        ui.add(
                            egui::Label::new(egui::RichText::new(props.join(", ")).weak())
                                .truncate(),
                        );
                    });
                }
            });
        if talk.is_some() {
            self.show_side(crate::Side::Talk);
            self.start_talk(topics, catalog, talk);
        }
    }
}
