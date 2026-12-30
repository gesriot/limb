//! A name for something new. It is typed above the first list.

use egui::{Key, TextEdit, Ui};
use limb_topics::{Catalog, GREETING, Kind, Quest, Text, Topic, Topics, slug};

use crate::{Editor, Request, error_color};

/// A name that is being typed.
pub struct Naming {
    what: What,
    text: String,
    error: Option<String>,
    started: bool,
}

#[derive(Clone, PartialEq, Eq)]
pub enum What {
    Topic(Kind),
    /// Another ID for a topic.
    Id(String),
    /// Another file with topics.
    Dialogue,
    Quest,
    /// A property of speakers, like a race.
    Property,
    /// A value of a property.
    Value(String),
}

impl What {
    fn hint(&self) -> String {
        match self {
            Self::Topic(Kind::Call) => "ID of the new call".to_owned(),
            Self::Topic(_) => "Name of the new topic".to_owned(),
            Self::Id(_) => "New ID".to_owned(),
            Self::Dialogue => "Name of the new dialogue".to_owned(),
            Self::Quest => "Title of the new quest".to_owned(),
            Self::Property => "Name of the property: race, guild".to_owned(),
            Self::Value(property) => format!("New value for {property}"),
        }
    }
}

impl Editor {
    pub(crate) fn start_naming(&mut self, what: What) {
        self.naming = Some(Naming {
            text: match &what {
                What::Id(id) => id.clone(),
                _ => String::new(),
            },
            what,
            error: None,
            started: false,
        });
    }

    pub(crate) fn naming_ui(&mut self, ui: &mut Ui, topics: &mut Topics, catalog: &Catalog) {
        let Some(mut naming) = self.naming.take() else {
            return;
        };
        ui.weak(format!("{}, then Enter", naming.what.hint()));
        let field = ui.add(TextEdit::singleline(&mut naming.text).desired_width(f32::INFINITY));
        if !naming.started {
            field.request_focus();
            naming.started = true;
        }
        if field.changed() {
            naming.error = None;
        }
        if let Some(error) = &naming.error {
            ui.colored_label(error_color(ui), error);
        }
        if field.lost_focus() {
            if !ui.input(|input| input.key_pressed(Key::Enter)) || naming.text.trim().is_empty() {
                return;
            }
            match self.name(topics, catalog, &naming.what, naming.text.trim()) {
                Ok(()) => return,
                Err(error) => {
                    naming.error = Some(error);
                    field.request_focus();
                }
            }
        }
        self.naming = Some(naming);
    }

    fn name(
        &mut self,
        topics: &mut Topics,
        catalog: &Catalog,
        what: &What,
        name: &str,
    ) -> Result<(), String> {
        match what {
            What::Topic(kind) => {
                let id = self.add_topic(topics, *kind, name)?;
                self.choose_topic(&id);
                self.topic_list.show_chosen();
            }
            What::Id(old) => {
                self.edit_all(topics, "Change ID", None, |topics| {
                    topics.rename_topic(old, name)
                })
                .map_err(|error| error.to_string())?;
                self.choose_topic(name);
                self.topic_list.show_chosen();
            }
            What::Dialogue => self.requests.push(Request::New(name.to_owned())),
            What::Quest => {
                let known = &catalog.facts.journal;
                let id = slug(name, |id| {
                    topics.quests().contains_key(id) || known.contains_key(id)
                });
                let quest = Quest {
                    title: Some(Text::new(&self.language, name)),
                    entries: Vec::new(),
                };
                self.edit_all(topics, "New Quest", None, |topics| {
                    topics.quests_mut().insert(id.clone(), quest);
                });
                self.choose_quest(topics, &id);
            }
            What::Property => {
                let id = slug(name, |_| false);
                if topics.speakers().contains_key(&id) {
                    return Err(format!("{id} is there already"));
                }
                self.edit_all(topics, "New Property", None, |topics| {
                    topics.speakers_mut().entry(id.clone()).or_default();
                });
                self.choose_value(topics, &id, None);
                self.start_naming(What::Value(id));
                return Ok(());
            }
            What::Value(property) => {
                self.edit_all(topics, "New Value", None, |topics| {
                    let values = topics.speakers_mut().entry(property.clone());
                    values.or_default().insert(name.to_owned());
                });
                let value = limb_gameplay::Fact::String(name.to_owned());
                self.choose_value(topics, property, Some(value));
            }
        }
        Ok(())
    }

    /// Add a topic with a name of its own. Returns its ID.
    pub(crate) fn add_topic(
        &mut self,
        topics: &mut Topics,
        kind: Kind,
        name: &str,
    ) -> Result<String, String> {
        let same = topics.of(Kind::Topic).find(|(_, topic)| {
            topic.name.get(&self.language).to_lowercase() == name.to_lowercase()
        });
        if let Some((id, _)) = same.filter(|_| kind == Kind::Topic) {
            return Err(format!("{id} has this name"));
        }
        let id = slug(name, |id| topics.is_taken(id) || id == GREETING);
        let topic = Topic {
            kind,
            name: match kind {
                Kind::Call => Text::default(),
                _ => Text::new(&self.language, name),
            },
            ..Topic::default()
        };
        self.edit_all(topics, "New Topic", None, |topics| {
            topics.add_topic(&id, topic)
        })
        .map_err(|error| error.to_string())?;
        Ok(id)
    }
}
