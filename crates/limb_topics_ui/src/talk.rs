//! A test talk with one person. It runs the code a game would run, on a small
//! simulated game whose state can be changed below.

use std::sync::Arc;

use egui::{
    Align, CollapsingHeader, CursorIcon, DragValue, Label, Panel, RichText, ScrollArea, Sense,
    Slider, Ui,
};
use limb_gameplay::{EffectAction, Fact, JournalContent};
use limb_topics::{
    Catalog, Choice as Reply, Conversation, Kind, Library, Line, Link, Place, Simulation, Then,
    Topics, status_name,
};

use crate::{
    Editor, Part, Request, Version,
    describe::Names,
    fields::label,
    pick::{Choice, Pick},
    warning_color,
    when::{choices, value_ui},
};

#[derive(Default)]
pub struct Talk {
    running: Option<Running>,
}

struct Running {
    library: Library,
    /// The catalog with the quests of the file, which it may not have yet.
    catalog: Arc<Catalog>,
    /// What the topics were when it began.
    version: Version,
    language: String,
    game: Simulation,
    talk: Option<Conversation>,
    log: Vec<Entry>,
    /// Go to the end of the log.
    follow: bool,
}

enum Entry {
    /// What the player asked or replied.
    Player(String),
    Said(Said),
    /// What happened because of it.
    Note(String),
    Warning(String),
}

struct Said {
    place: Place,
    text: String,
    links: Vec<Link>,
    sound: Option<String>,
}

impl Running {
    fn greet(&mut self, catalog: &Catalog) {
        self.log.clear();
        self.talk = None;
        match self.library.greet(&self.game.host(catalog)) {
            Some((talk, line)) => {
                self.talk = Some(talk);
                self.say(catalog, line);
            }
            None => self.warn("Nothing to say: no greeting fits"),
        }
    }

    fn warn(&mut self, text: &str) {
        self.log.push(Entry::Warning(text.to_owned()));
        self.follow = true;
    }

    fn say(&mut self, catalog: &Catalog, line: Line) {
        // The text is filled in first: it is about how things are now.
        let source = line.answer.text.shown(&self.language).to_owned();
        let game = &mut self.game;
        let text = game.fill(catalog, &self.library, &self.language, &source);
        let known = game.known.clone();
        let done = game.carry_out(catalog, &line);
        let links = game.hear(catalog, &self.library, &text);
        self.log.push(Entry::Said(Said {
            place: Place {
                topic: Some(line.topic.clone()),
                answer: Some(line.answer.id.clone()),
                ..Place::default()
            },
            text,
            links,
            sound: line.answer.sound.clone(),
        }));
        let names = Names {
            topics: self.library.topics(),
            catalog,
            language: &self.language,
        };
        for result in done {
            self.log.push(match result {
                Ok(action) => Entry::Note(what_happened(&names, &action)),
                Err(error) => Entry::Warning(error),
            });
        }
        for topic in self.game.known.difference(&known) {
            let text = format!("New topic: {}", names.topic(topic));
            self.log.push(Entry::Note(text));
        }
        match self.talk.as_ref().and_then(Conversation::end) {
            Some(Then::Dialogue(path)) => {
                self.log.push(Entry::Note(format!("It goes on in {path}")));
            }
            Some(_) => self.log.push(Entry::Note("The end".to_owned())),
            None => {}
        }
        self.follow = true;
    }

    fn ask(&mut self, catalog: &Catalog, topic: &str) {
        let name = Names {
            topics: self.library.topics(),
            catalog,
            language: &self.language,
        }
        .topic(topic)
        .to_owned();
        self.log.push(Entry::Player(name));
        let host = self.game.host(catalog);
        let talk = self.talk.as_mut();
        match talk.and_then(|talk| talk.ask(&self.library, &host, topic)) {
            Some(line) => self.say(catalog, line),
            None => self.warn("Nothing to say"),
        }
    }

    fn choose(&mut self, catalog: &Catalog, choice: &Reply) {
        let text = choice.text.shown(&self.language).to_owned();
        self.log.push(Entry::Player(text));
        let host = self.game.host(catalog);
        let talk = self.talk.as_mut();
        match talk.and_then(|talk| talk.choose(&self.library, &host, &choice.id)) {
            Some(line) => self.say(catalog, line),
            None => self.warn("No answer to this fits"),
        }
    }

    /// The conversation. Returns the place the user wants to see.
    fn conversation_ui(
        &mut self,
        ui: &mut Ui,
        catalog: &Catalog,
        requests: &mut Vec<Request>,
    ) -> Option<Place> {
        let mut target = None;
        let mut asked = None;
        let mut chosen = None;
        let (replies, over) = match &self.talk {
            Some(talk) => (talk.choices().to_vec(), talk.end().is_some()),
            None => (Vec::new(), true),
        };
        let ready = !over && replies.is_empty();
        let topics = match &self.talk {
            Some(talk) if ready => self.game.topics(catalog, &self.library, talk),
            _ => Vec::new(),
        };
        Panel::bottom(ui.id().with("topics-replies"))
            .resizable(false)
            .show(ui, |ui| {
                ui.add_space(4.0);
                for choice in replies {
                    if ui.link(choice.text.shown(&self.language)).clicked() {
                        chosen = Some(choice);
                    }
                }
                ui.horizontal_wrapped(|ui| {
                    let names = Names {
                        topics: self.library.topics(),
                        catalog,
                        language: &self.language,
                    };
                    for topic in topics {
                        if ui.button(names.topic(&topic)).clicked() {
                            asked = Some(topic.clone());
                        }
                    }
                });
                if over && ui.button("Talk again").clicked() {
                    self.greet(catalog);
                }
                ui.add_space(4.0);
            });
        let follow = std::mem::take(&mut self.follow);
        ScrollArea::vertical()
            .id_salt("topics-log")
            .auto_shrink(false)
            .show(ui, |ui| {
                for entry in &self.log {
                    match entry {
                        Entry::Player(text) => {
                            ui.add_space(4.0);
                            ui.label(RichText::new(text).strong().color(Part::Who.color(ui)));
                        }
                        Entry::Said(said) => {
                            if let Some(topic) = said_ui(ui, said) {
                                asked = Some(topic);
                            }
                            ui.horizontal(|ui| {
                                let link = ui.link(RichText::new("edit").small());
                                if link.on_hover_text("Go to this answer").clicked() {
                                    target = Some(said.place.clone());
                                }
                                if let Some(sound) = &said.sound
                                    && ui.link(RichText::new("play").small()).clicked()
                                {
                                    requests.push(Request::Play(sound.clone()));
                                }
                            });
                        }
                        Entry::Note(text) => {
                            ui.label(RichText::new(text).small().color(Part::Then.color(ui)));
                        }
                        Entry::Warning(text) => {
                            ui.colored_label(warning_color(ui), text);
                        }
                    }
                }
                if follow {
                    ui.scroll_to_cursor(Some(Align::Max));
                }
            });
        // While a reply is awaited, links do nothing.
        if let Some(topic) = asked.filter(|_| ready) {
            self.ask(catalog, &topic);
        }
        if let Some(choice) = chosen {
            self.choose(catalog, &choice);
        }
        target
    }

    /// Everything conditions can look at.
    fn state_ui(&mut self, ui: &mut Ui, catalog: &Catalog) {
        let topics = self.library.topics().clone();
        let language = self.language.clone();
        let names = Names {
            topics: &topics,
            catalog,
            language: &language,
        };
        let game = &mut self.game;
        ui.horizontal(|ui| {
            label(ui, "Hour");
            let mut hour = game.clock.time().hour;
            if ui.add(Slider::new(&mut hour, 0..=23)).changed() {
                game.set_hour(hour);
            }
        });
        CollapsingHeader::new("Facts").show(ui, |ui| {
            for name in catalog.facts.facts.keys() {
                let Ok(Some(value)) = catalog.facts.get_fact(&game.facts, name) else {
                    continue;
                };
                let mut value = value.clone();
                ui.horizontal(|ui| {
                    if value_ui(ui, name, &names, &mut value) {
                        let _ = game.facts.set(name, value);
                    }
                    ui.label(name);
                });
            }
        });
        CollapsingHeader::new("What the speaker remembers").show(ui, |ui| {
            for name in catalog.facts.speaker.keys() {
                let Ok(value) = catalog.facts.get_memory(&game.memory().values, name) else {
                    continue;
                };
                let mut value: Fact = value.clone();
                ui.horizontal(|ui| {
                    if value_ui(ui, name, &names, &mut value) {
                        game.memory_mut().values.insert(name.clone(), value);
                    }
                    ui.label(name);
                });
            }
        });
        CollapsingHeader::new("Items of the player").show(ui, |ui| {
            let mut has: Vec<String> = game.items.stacks.iter().map(|it| it.id.clone()).collect();
            has.sort();
            for id in has {
                ui.horizontal(|ui| {
                    let mut count = u32::try_from(game.items.count(&id)).unwrap_or(u32::MAX);
                    if ui.add(DragValue::new(&mut count)).changed() {
                        game.set_item(&id, count);
                    }
                    ui.label(names.item(&id));
                    let mut wears = game.wears(&id);
                    if ui.checkbox(&mut wears, "worn").changed() {
                        game.wear(&id, wears);
                    }
                });
            }
            let items = catalog.items.iter();
            let items: Vec<_> = items
                .map(|(id, _)| (id.to_owned(), names.item(id).to_owned()))
                .collect();
            let picked = Pick {
                salt: "topics-talk-item",
                current: None,
                blank: Some("Give..."),
                width: 150.0,
                free: false,
            }
            .show(ui, choices(&items));
            if let Some(Some(id)) = picked {
                game.set_item(&id, 1);
            }
        });
        CollapsingHeader::new("Topics the player knows").show(ui, |ui| {
            for (id, _) in topics.of(Kind::Topic) {
                let mut known = game.known.contains(id);
                if ui.checkbox(&mut known, names.topic(id)).changed() {
                    if known {
                        game.known.insert(id.to_owned());
                    } else {
                        game.known.remove(id);
                    }
                }
            }
        });
        CollapsingHeader::new("Journal").show(ui, |ui| {
            for (group, status) in game.journal.groups() {
                let title = names.quest(group);
                ui.strong(format!("{title} ({})", status_name(status)));
                for entry in game.journal.entries(Some(group)) {
                    if let JournalContent::Game { key, .. } = &entry.content {
                        ui.label(names.entry(key));
                    }
                }
            }
        });
    }
}

fn what_happened(names: &Names<'_>, action: &EffectAction) -> String {
    match action {
        EffectAction::Fact(name, value) => format!("{name} = {}", names.value(value)),
        EffectAction::Memory(name, value) => {
            format!("Remembers: {name} = {}", names.value(value))
        }
        EffectAction::Close(id) => format!("Never again: {}", names.answer(id)),
        EffectAction::Event(name) => format!("Event {name}: a script does the rest"),
        EffectAction::JournalAdd(_, key) => format!("Journal: {}", names.entry(key)),
        EffectAction::JournalStatus(group, status) => {
            format!(
                "Quest \"{}\" is {}",
                names.quest(group),
                status_name(*status)
            )
        }
        EffectAction::GiveItem(id, count) => format!("Got {count} × {}", names.item(id)),
        EffectAction::TakeItem(id, count) => format!("Lost {count} × {}", names.item(id)),
    }
}

/// A line with its links. Returns the topic the user clicked.
fn said_ui(ui: &mut Ui, said: &Said) -> Option<String> {
    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = ui.available_width();
    let font = egui::TextStyle::Body.resolve(ui.style());
    let plain = egui::TextFormat::simple(font.clone(), ui.visuals().text_color());
    let marked = egui::TextFormat::simple(font, ui.visuals().hyperlink_color);
    let mut at = 0;
    for link in &said.links {
        job.append(&said.text[at..link.range.start], 0.0, plain.clone());
        job.append(&said.text[link.range.clone()], 0.0, marked.clone());
        at = link.range.end;
    }
    job.append(&said.text[at..], 0.0, plain);
    let label = Label::new(job).selectable(false).sense(Sense::click());
    let (origin, galley, response) = label.layout_in_ui(ui);
    ui.painter()
        .galley(origin, galley.clone(), ui.visuals().text_color());
    let letter = galley.cursor_from_pos(response.hover_pos()? - origin).index;
    let byte = said.text.char_indices().nth(letter.into())?.0;
    let mut links = said.links.iter();
    let link = links.find(|link| link.range.contains(&byte))?;
    let response = response.on_hover_cursor(CursorIcon::PointingHand);
    response.clicked().then(|| link.topic.clone())
}

impl Editor {
    /// Begin a talk with the latest edits. The state of the game stays: a
    /// test often takes several tries.
    pub(crate) fn start_talk(
        &mut self,
        topics: &Topics,
        catalog: &Catalog,
        person: Option<String>,
    ) {
        let game = self.talk.running.take().map(|old| old.game);
        let mut own = catalog.clone();
        own.facts = catalog.facts_with(topics);
        let catalog = Arc::new(own);
        let mut running = Running {
            library: Library::new(topics.clone(), &self.language),
            catalog: catalog.clone(),
            version: self.version(),
            language: self.language.clone(),
            game: game.unwrap_or_default(),
            talk: None,
            log: Vec::new(),
            follow: false,
        };
        if let Some(person) = person {
            running.game.meet(&catalog, &person);
        }
        if !running.game.person.is_empty() {
            running.greet(&catalog);
        }
        self.talk.running = Some(running);
    }

    pub(crate) fn talk_ui(&mut self, ui: &mut Ui, topics: &Topics, catalog: &Catalog) {
        let version = self.version();
        let Some(running) = &mut self.talk.running else {
            return;
        };
        let own = running.catalog.clone();
        let mut start = None;
        ui.horizontal(|ui| {
            let id = running.game.person.clone();
            let people = catalog.people.keys().map(|id| Choice {
                id,
                note: catalog.person_name(&self.language, id),
            });
            start = Pick {
                salt: "topics-talk-person",
                current: (!id.is_empty()).then_some(id.as_str()),
                blank: None,
                width: 150.0,
                free: false,
            }
            .show(ui, people)
            .flatten();
            let old = running.version != version || running.language != self.language;
            let text = if old { "Restart *" } else { "Restart" };
            let hint = if old {
                "The topics were edited since this talk began"
            } else {
                "Begin this talk again"
            };
            if ui.button(text).on_hover_text(hint).clicked() {
                start = Some(id.clone());
            }
            let hint = "Forget what happened: facts, memories, items and the journal";
            if ui.button("New game").on_hover_text(hint).clicked() {
                running.game = Simulation::default();
                start = Some(id);
            }
        });
        let mut target = None;
        Panel::bottom(ui.id().with("topics-state"))
            .resizable(true)
            .default_size(210.0)
            .size_range(40.0..=(ui.available_height() - 120.0).max(50.0))
            .show(ui, |ui| {
                ScrollArea::vertical()
                    .id_salt("topics-state")
                    .auto_shrink(false)
                    .show(ui, |ui| running.state_ui(ui, &own));
            });
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ui, |ui| {
                target = running.conversation_ui(ui, &own, &mut self.requests);
            });
        if start.is_some() {
            self.start_talk(topics, catalog, start);
        }
        if let Some(target) = target {
            self.go_to(topics, &target);
        }
    }
}
