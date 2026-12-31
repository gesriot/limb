//! A small game around a conversation, to try topics without the engine.

use std::collections::{BTreeMap, BTreeSet};

use limb_gameplay::{
    Clock, ClockSnapshot, DialogueMemory, EffectAction, EvalContext, Fact, Facts, Journal,
};
use limb_scene::{EquipmentSlots, EquippedItem, Inventory};

use crate::{Catalog, Conversation, Host, Library, Line, Link};

/// Facts, the player and what everybody remembers.
#[derive(Clone, Default)]
pub struct Simulation {
    pub facts: Facts,
    pub items: Inventory,
    pub equipment: EquipmentSlots,
    pub journal: Journal,
    pub clock: Clock,
    /// Topics the player has heard of.
    pub known: BTreeSet<String>,
    /// By person.
    pub memories: BTreeMap<String, DialogueMemory>,
    /// Who talks now.
    pub person: String,
    pub props: BTreeMap<String, Fact>,
}

/// The one file of a simulation. Visits are kept by file.
const PATH: &str = "";
static NOBODY: DialogueMemory = DialogueMemory {
    values: BTreeMap::new(),
    visits: BTreeMap::new(),
    closed: BTreeMap::new(),
};
static NO_VISITS: BTreeMap<String, u64> = BTreeMap::new();
static NOTHING_CLOSED: BTreeSet<String> = BTreeSet::new();

impl Simulation {
    pub fn meet(&mut self, catalog: &Catalog, person: &str) {
        person.clone_into(&mut self.person);
        let found = catalog.people.get(person);
        self.props = found.map(|it| it.props.clone()).unwrap_or_default();
    }

    pub fn memory(&self) -> &DialogueMemory {
        self.memories.get(&self.person).unwrap_or(&NOBODY)
    }

    pub fn memory_mut(&mut self) -> &mut DialogueMemory {
        self.memories.entry(self.person.clone()).or_default()
    }

    pub fn host<'a>(&'a self, catalog: &'a Catalog) -> Host<'a> {
        let memory = self.memory();
        Host {
            state: EvalContext {
                facts: &self.facts,
                catalog: &catalog.facts,
                items: &catalog.items,
                player: Some(&self.items),
                player_equipment: Some(&self.equipment),
                clock: &self.clock,
                speaker: &self.props,
                memory: &memory.values,
                visits: memory.visits.get(PATH).unwrap_or(&NO_VISITS),
            },
            closed: memory.closed.get(PATH).unwrap_or(&NOTHING_CLOSED),
            known: &self.known,
        }
    }

    /// Let a said line have its effects. Returns what happened, or why it did
    /// not.
    pub fn carry_out(
        &mut self,
        catalog: &Catalog,
        line: &Line,
    ) -> Vec<Result<EffectAction, String>> {
        let visits = self.memory_mut().visits.entry(PATH.to_owned());
        *visits
            .or_default()
            .entry(line.answer.id.clone())
            .or_default() += 1;
        self.known.extend(line.answer.opens.iter().cloned());
        let mut done = Vec::new();
        for effect in &line.effects {
            // Each effect sees what the one before has done.
            let action = effect.eval(&self.host(catalog).state);
            done.push(match action {
                Ok(action) => self.apply(catalog, action),
                Err(error) => Err(error.to_string()),
            });
        }
        done
    }

    fn apply(&mut self, catalog: &Catalog, action: EffectAction) -> Result<EffectAction, String> {
        let facts = &catalog.facts;
        match &action {
            EffectAction::Fact(name, value) => facts
                .set_fact(&mut self.facts, name, value.clone())
                .map_err(|error| error.to_string())?,
            EffectAction::Memory(name, value) => facts
                .set_memory(&mut self.memory_mut().values, name, value.clone())
                .map_err(|error| error.to_string())?,
            EffectAction::Close(answer) => {
                let closed = self.memory_mut().closed.entry(PATH.to_owned());
                closed.or_default().insert(answer.clone());
            }
            EffectAction::JournalAdd(group, key) => {
                self.journal
                    .add(facts, group, key, BTreeMap::new())
                    .map_err(|error| error.to_string())?;
            }
            EffectAction::JournalStatus(group, status) => self
                .journal
                .set_status(facts, group, *status)
                .map_err(|error| error.to_string())?,
            EffectAction::GiveItem(id, count) => {
                let has = u32::try_from(self.items.count(id)).unwrap_or(u32::MAX);
                self.set_item(id, has.saturating_add(*count));
            }
            EffectAction::TakeItem(id, count) => {
                if self.items.count(id) < u64::from(*count) {
                    return Err(format!("the player does not have {count} × {id}"));
                }
                self.items.remove(id, *count);
            }
            // Only the game knows what an event does.
            EffectAction::Event(_) => {}
        }
        Ok(action)
    }

    pub fn set_item(&mut self, id: &str, count: u32) {
        self.items.remove(id, u32::MAX);
        if count > 0 {
            // One big stack: limits of stacks do not matter here.
            let _ = self.items.add(id, count, None, u32::MAX);
        }
    }

    pub fn wears(&self, id: &str) -> bool {
        self.equipment.values().any(|item| item.id == id)
    }

    pub fn wear(&mut self, id: &str, wears: bool) {
        self.equipment.retain(|_, item| item.id != id);
        if wears {
            let item = EquippedItem {
                id: id.to_owned(),
                state: None,
            };
            self.equipment.insert(id.to_owned(), item);
        }
    }

    pub fn set_hour(&mut self, hour: u8) {
        let time = ClockSnapshot {
            seconds: f64::from(hour.min(23)) * 3600.0,
            ..self.clock.snapshot()
        };
        if let Ok(clock) = Clock::from_snapshot(time) {
            self.clock = clock;
        }
    }

    /// A text of an author as this speaker says it. A value that is the key
    /// of a text in the project stands for that text.
    pub fn fill(&self, catalog: &Catalog, library: &Library, language: &str, text: &str) -> String {
        let mut args = library.args(&self.host(catalog).state);
        for value in args.values_mut() {
            if let Fact::String(key) = value
                && let Some(text) = catalog.text(language, key)
            {
                *key = text.to_owned();
            }
        }
        match catalog.messages.get(language) {
            Some(messages) => messages.fill(text, &args),
            None => crate::fluent::Messages::default().fill(text, &args),
        }
    }

    /// Links of a filled text. The player learns their topics.
    pub fn hear(&mut self, catalog: &Catalog, library: &Library, text: &str) -> Vec<Link> {
        let links = library.links(&self.host(catalog), text);
        self.known.extend(links.iter().map(|it| it.topic.clone()));
        links
    }

    pub fn topics(&self, catalog: &Catalog, library: &Library, talk: &Conversation) -> Vec<String> {
        talk.topics(library, &self.host(catalog))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Answer, Choice, GREETING, IdError, Person, Target, Text, Then, Topic, Topics};

    fn answer(id: &str, text: &str, conditions: &[&str]) -> Answer {
        Answer {
            id: id.into(),
            text: Text::new("en", text),
            conditions: conditions.iter().map(|it| (*it).to_owned()).collect(),
            ..Answer::default()
        }
    }

    fn story() -> Result<Topics, IdError> {
        let mut topics = Topics::default();
        topics.args.insert("who".into(), "speaker.name".into());
        let greetings = vec![
            answer("night", "Go away!", &["fact(\"time.hour\") >= 22"]),
            Answer {
                effects: vec!["mem.met = true".into()],
                ..answer(
                    "first",
                    "I am { $who }. The bell is gone.",
                    &["not mem.met"],
                )
            },
            answer("later", "You again.", &[]),
        ];
        topics.edit_topic(GREETING, |topic| topic.answers = greetings);
        let yes = Choice {
            id: "yes".into(),
            text: Text::new("en", "I will help"),
            to: vec![Target::Answer("thanks".into())],
        };
        // It leads back to where the talk was.
        let again = Choice {
            id: "again".into(),
            text: Text::new("en", "What happened?"),
            to: vec![Target::Topic("cliff".into()), Target::Topic("bell".into())],
        };
        let bell = vec![
            Answer {
                reply: true,
                effects: vec![
                    "give_item(\"rope\", 2)".into(),
                    "mem.trust += item(\"rope\")".into(),
                    "journal(\"bell\", \"journal-bell-1\")".into(),
                    "close(\"ask\")".into(),
                ],
                opens: vec!["cliff".into()],
                ..answer("thanks", "Take a rope to the cliff.", &[])
            },
            Answer {
                choices: vec![yes, again],
                ..answer(
                    "ask",
                    "It fell from the tower. Will you help?",
                    &["speaker.role == \"ringer\""],
                )
            },
            Answer {
                then: Then::End,
                ..answer("bye", "Ask somebody else.", &[])
            },
        ];
        for (id, name, answers) in [
            ("bell", "bell", bell),
            (
                "cliff",
                "cliff",
                vec![answer("steep", "Steep.", &["mem.trust > 1"])],
            ),
            (
                "smith",
                "tower",
                vec![answer("smith", "No.", &["speaker.role == \"smith\""])],
            ),
        ] {
            let name = Text::new("en", name);
            let topic = Topic {
                name,
                answers,
                ..Topic::default()
            };
            topics.add_topic(id, topic)?;
        }
        Ok(topics)
    }

    fn town() -> Result<Catalog, Box<dyn std::error::Error>> {
        let item = r#"(name: "rope", description: "rope", icon: "items/rope.png", world: "prefabs/rope.prefab.ron", stack: 5)"#;
        let folder = tempfile::tempdir()?;
        std::fs::create_dir(folder.path().join("items"))?;
        std::fs::write(folder.path().join("items/rope.item.ron"), item)?;
        let items = limb_gameplay::ItemCatalog::read(folder.path())?;
        let mut catalog = Catalog {
            languages: vec!["en".into()],
            facts: ron::from_str(
                r#"(version: 1, speaker: {"met": Bool(false), "trust": Number(0.0)},
                    journal: {"bell": (title: "bell")})"#,
            )?,
            items,
            ..Catalog::default()
        };
        for (name, role) in [("Mira", "ringer"), ("Bram", "smith")] {
            let text = |text: &str| Fact::String(text.into());
            let props = [("name", text(name)), ("role", text(role))];
            let person = Person {
                props: props.map(|(name, value)| (name.to_owned(), value)).into(),
                ..Person::default()
            };
            catalog.people.insert(name.into(), person);
        }
        Ok(catalog)
    }

    #[test]
    fn a_whole_conversation_runs() -> Result<(), Box<dyn std::error::Error>> {
        let catalog = town()?;
        assert!(catalog.items.get("rope").is_some());
        let library = Library::new(story()?, "en");
        let mut game = Simulation::default();
        game.meet(&catalog, "Mira");

        let (mut talk, line) = library.greet(&game.host(&catalog)).ok_or("no greeting")?;
        assert_eq!(line.answer.id, "first");
        assert!(game.carry_out(&catalog, &line).iter().all(Result::is_ok));
        let text = game.fill(&catalog, &library, "en", line.answer.text.get("en"));
        assert_eq!(text, "I am Mira. The bell is gone.");
        // The name of a topic in a text teaches the topic.
        assert_eq!(game.hear(&catalog, &library, &text).len(), 1);
        assert_eq!(game.topics(&catalog, &library, &talk), ["bell"]);
        assert!(talk.ask(&library, &game.host(&catalog), "smith").is_none());

        let line = talk.ask(&library, &game.host(&catalog), "bell");
        let line = line.ok_or("no answer")?;
        assert_eq!(line.answer.id, "ask");
        game.carry_out(&catalog, &line);
        // Mira has nothing to say about the tower, so it is no link.
        assert!(
            game.hear(&catalog, &library, "It fell from the tower.")
                .is_empty()
        );
        assert_eq!(talk.choices().len(), 2);
        assert!(talk.ask(&library, &game.host(&catalog), "bell").is_none());

        // Mira does not talk about the cliff yet, so the next place counts.
        let line = talk.choose(&library, &game.host(&catalog), "again");
        assert_eq!(line.map(|line| line.answer.id).as_deref(), Some("ask"));
        assert_eq!(talk.choices().len(), 2);

        let line = talk.choose(&library, &game.host(&catalog), "yes");
        let line = line.ok_or("no reply")?;
        assert_eq!(line.answer.id, "thanks");
        let done = game.carry_out(&catalog, &line);
        assert!(done.iter().all(Result::is_ok), "{done:?}");
        assert_eq!(game.items.count("rope"), 2);
        assert_eq!(game.memory().values.get("trust"), Some(&Fact::Number(2.0)));
        assert_eq!(game.journal.entries(Some("bell")).count(), 1);
        assert_eq!(game.topics(&catalog, &library, &talk), ["bell", "cliff"]);

        // "ask" is closed now, so the last answer is left, and it is the end.
        let line = talk.ask(&library, &game.host(&catalog), "bell");
        assert_eq!(line.map(|line| line.answer.id).as_deref(), Some("bye"));
        assert_eq!(talk.end(), Some(&Then::End));
        assert!(talk.ask(&library, &game.host(&catalog), "cliff").is_none());

        let greeting = |game: &Simulation| {
            let greeting = library.greet(&game.host(&catalog));
            greeting.map(|(_, line)| line.answer.id)
        };
        assert_eq!(greeting(&game).as_deref(), Some("later"));
        game.set_hour(23);
        assert_eq!(greeting(&game).as_deref(), Some("night"));
        // Everybody remembers for himself.
        game.set_hour(9);
        game.meet(&catalog, "Bram");
        assert_eq!(greeting(&game).as_deref(), Some("first"));
        Ok(())
    }

    #[test]
    fn effects_that_fail_are_told() -> Result<(), Box<dyn std::error::Error>> {
        let catalog = town()?;
        let mut topics = Topics::default();
        let effects = [
            "take_item(\"rope\", 1)",
            "mem.nothing = 1",
            "event(\"bell\")",
        ];
        let answer = Answer {
            effects: effects.map(str::to_owned).into(),
            ..Answer::default()
        };
        topics.insert_answer(GREETING, None, answer);
        let library = Library::new(topics, "en");
        let mut game = Simulation::default();
        let (_, line) = library.greet(&game.host(&catalog)).ok_or("no greeting")?;
        let done = game.carry_out(&catalog, &line);
        let done: Vec<bool> = done.iter().map(Result::is_ok).collect();
        assert_eq!(done, [false, false, true]);
        Ok(())
    }

    #[test]
    fn only_conditions_about_the_speaker_tell_who_could_say_it()
    -> Result<(), Box<dyn std::error::Error>> {
        let catalog = town()?;
        let who = |conditions: &[&str]| -> Vec<String> {
            let answer = answer("a", "", conditions);
            let people = catalog.people.iter();
            people
                .filter(|(_, person)| person.could_say(None, &answer))
                .map(|(name, _)| name.clone())
                .collect()
        };
        assert_eq!(
            who(&["speaker.role == \"smith\"", "mem.trust > 5"]),
            ["Bram"]
        );
        assert_eq!(who(&["not (speaker.role == \"smith\")"]), ["Mira"]);
        assert_eq!(who(&["speaker.guild == \"none\""]), Vec::<String>::new());
        assert_eq!(who(&["mem.trust > 5"]).len(), 2);
        assert_eq!(who(&["((("]).len(), 0);
        Ok(())
    }

    #[test]
    fn a_whole_topic_can_have_conditions() -> Result<(), Box<dyn std::error::Error>> {
        let catalog = town()?;
        let mut topics = story()?;
        topics.edit_topic("bell", |topic| {
            topic.conditions = vec!["speaker.role == \"ringer\"".into(), "not mem.met".into()];
        });
        let topic = topics.topic("bell").ok_or("no topic")?.clone();
        let answers = |id: &str| topic.answers.iter().find(|it| it.id == id);
        let library = Library::new(topics.clone(), "en");
        let mut game = Simulation::default();
        let can_ask = |game: &Simulation| library.answers(&game.host(&catalog), "bell");
        // Bram is no ringer, although the last answer is for anybody.
        game.meet(&catalog, "Bram");
        assert!(!can_ask(&game));
        let bye = answers("bye").ok_or("no answer")?;
        assert!(!catalog.people["Bram"].could_say(Some(&topic), bye));
        assert!(catalog.people["Mira"].could_say(Some(&topic), bye));
        game.meet(&catalog, "Mira");
        assert!(can_ask(&game));
        // What the topic asks for can change while a reply is on its way.
        let (mut talk, line) = library.greet(&game.host(&catalog)).ok_or("no greeting")?;
        let host = game.host(&catalog);
        assert!(talk.ask(&library, &host, "bell").is_some());
        game.carry_out(&catalog, &line);
        assert!(!can_ask(&game));
        let line = talk.choose(&library, &game.host(&catalog), "yes");
        assert_eq!(line.map(|line| line.answer.id).as_deref(), Some("thanks"));
        let thanks = answers("thanks").ok_or("no answer")?;
        assert!(catalog.people["Bram"].could_say(Some(&topic), thanks));
        // A condition that cannot be read keeps everybody away.
        topics.edit_topic("bell", |topic| topic.conditions = vec!["(((".into()]);
        let library = Library::new(topics, "en");
        assert!(!library.answers(&Simulation::default().host(&catalog), "bell"));
        Ok(())
    }
}
