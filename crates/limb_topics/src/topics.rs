//! The content of one file: topics with their answers.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use limb_scene::Uuid;
use serde::{Deserialize, Serialize};

use crate::Text;

/// The one list of greetings every file has.
pub const GREETING: &str = "greeting";
/// No topic has this ID: the titles of quests have it in their keys.
pub(crate) const QUEST: &str = "quest";
const ID_LENGTH: usize = 64;

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
pub enum Kind {
    /// The first words of a conversation.
    Greeting,
    /// Something the player can ask about.
    #[default]
    Topic,
    /// Lines the game asks for by name: a call in a fight, a refusal to trade.
    Call,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Topic {
    #[serde(default, skip_serializing_if = "is_default")]
    pub kind: Kind,
    /// What the player sees.
    #[serde(skip)]
    pub name: Text,
    /// Other forms of the name that count as a link, one in a line. They are
    /// no translations: a language without cases has none.
    #[serde(default, skip_serializing_if = "Text::is_empty", with = "lines")]
    pub forms: Text,
    /// All of these have to hold before somebody can be asked about it.
    /// Replies to choices do not wait for them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conditions: Vec<String>,
    /// From the most special answer to the most general one.
    #[serde(default)]
    pub answers: Vec<Answer>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Answer {
    /// Unique in the file. `visits("id")` and `close("id")` mean this.
    pub id: String,
    #[serde(skip)]
    pub text: Text,
    /// It is said only after a choice that leads to it, never when somebody
    /// asks about the topic.
    #[serde(default, skip_serializing_if = "is_default")]
    pub reply: bool,
    /// All of these have to hold.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conditions: Vec<String>,
    /// What happens when it is said, in this order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub effects: Vec<String>,
    /// Topics the player can ask about from now on.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub opens: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub choices: Vec<Choice>,
    #[serde(default, skip_serializing_if = "is_default")]
    pub then: Then,
    /// An audio file in the assets.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sound: Option<String>,
}

/// Something the player can reply.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Choice {
    pub id: String,
    #[serde(skip)]
    pub text: Text,
    /// Where it leads. The first one that fits follows, from the top.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub to: Vec<Target>,
}

/// Where a choice leads. It can be a place the conversation has been to.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Target {
    /// An answer, by its ID.
    Answer(String),
    /// As if the player asked about a topic.
    Topic(String),
}

/// A quest of the journal.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Quest {
    /// None when the project has the title somewhere else.
    pub title: Option<Text>,
    /// Keys of the entries, in the order of the story.
    pub entries: Vec<String>,
}

/// Properties of speakers with their values: races, guilds, trades.
pub type Speakers = BTreeMap<String, BTreeSet<String>>;

/// Where the conversation goes after an answer.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Then {
    #[default]
    Continue,
    End,
    /// A dialogue graph takes over.
    Dialogue(String),
}

fn is_default<T: Default + PartialEq>(value: &T) -> bool {
    *value == T::default()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MoveTo {
    Up,
    Down,
    First,
    Last,
    /// Before the answer at this place, or to the end.
    Before(usize),
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum IdError {
    #[error("{0:?} is not an ID: use a-z, 0-9 and _, a letter first, at most 64")]
    Invalid(String),
    #[error("{0:?} is taken")]
    Taken(String),
}

/// Topics of one file. Unchanged topics are shared between copies, so copies
/// are cheap and are compared quickly.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Topics {
    /// Names for texts: `{ $speaker }` with "speaker" as `speaker.name`.
    pub args: BTreeMap<String, String>,
    topics: BTreeMap<String, Arc<Topic>>,
    /// Texts of journal entries that this file writes, by their keys.
    journal: Arc<BTreeMap<String, Text>>,
    quests: Arc<BTreeMap<String, Quest>>,
    /// What authors want to ask for before anybody in a scene has it.
    speakers: Arc<Speakers>,
}

impl Default for Topics {
    fn default() -> Self {
        let greeting = Topic {
            kind: Kind::Greeting,
            ..Topic::default()
        };
        Self {
            args: BTreeMap::new(),
            topics: BTreeMap::from([(GREETING.to_owned(), Arc::new(greeting))]),
            journal: Arc::default(),
            quests: Arc::default(),
            speakers: Arc::default(),
        }
    }
}

impl Topics {
    /// Topics from a file. The greetings are there even when it has none.
    pub(crate) fn with(mut topics: BTreeMap<String, Arc<Topic>>) -> Self {
        let mut empty = Self::default();
        for (id, topic) in std::mem::take(&mut empty.topics) {
            topics.entry(id).or_insert(topic);
        }
        Self { topics, ..empty }
    }

    pub fn topic(&self, id: &str) -> Option<&Topic> {
        self.topics.get(id).map(Arc::as_ref)
    }

    pub fn shared(&self) -> &BTreeMap<String, Arc<Topic>> {
        &self.topics
    }

    pub fn topics(&self) -> impl Iterator<Item = (&str, &Topic)> {
        let topics = self.topics.iter();
        topics.map(|(id, topic)| (id.as_str(), topic.as_ref()))
    }

    pub fn of(&self, kind: Kind) -> impl Iterator<Item = (&str, &Topic)> {
        self.topics().filter(move |(_, topic)| topic.kind == kind)
    }

    pub fn answers(&self) -> impl Iterator<Item = (&str, &Answer)> {
        self.topics()
            .flat_map(|(id, topic)| topic.answers.iter().map(move |answer| (id, answer)))
    }

    /// The topic an answer belongs to, and the answer.
    pub fn answer(&self, id: &str) -> Option<(&str, &Answer)> {
        self.answers().find(|(_, answer)| answer.id == id)
    }

    pub fn journal(&self) -> &BTreeMap<String, Text> {
        &self.journal
    }

    pub fn journal_mut(&mut self) -> &mut BTreeMap<String, Text> {
        Arc::make_mut(&mut self.journal)
    }

    pub fn quests(&self) -> &BTreeMap<String, Quest> {
        &self.quests
    }

    pub fn quests_mut(&mut self) -> &mut BTreeMap<String, Quest> {
        Arc::make_mut(&mut self.quests)
    }

    pub fn speakers(&self) -> &Speakers {
        &self.speakers
    }

    pub fn speakers_mut(&mut self) -> &mut Speakers {
        Arc::make_mut(&mut self.speakers)
    }

    /// Whether a new topic cannot have this ID.
    pub fn is_taken(&self, id: &str) -> bool {
        id == QUEST || self.topics.contains_key(id)
    }

    pub fn add_topic(&mut self, id: &str, topic: Topic) -> Result<(), IdError> {
        if !valid_id(id) {
            return Err(IdError::Invalid(id.to_owned()));
        }
        if self.is_taken(id) {
            return Err(IdError::Taken(id.to_owned()));
        }
        self.topics.insert(id.to_owned(), Arc::new(topic));
        Ok(())
    }

    /// Give a topic another ID, also where answers lead to it.
    pub fn rename_topic(&mut self, old: &str, new: &str) -> Result<(), IdError> {
        if old == new {
            return Ok(());
        }
        if !valid_id(new) || old == GREETING {
            return Err(IdError::Invalid(new.to_owned()));
        }
        if self.is_taken(new) {
            return Err(IdError::Taken(new.to_owned()));
        }
        let Some(topic) = self.topics.remove(old) else {
            return Ok(());
        };
        self.topics.insert(new.to_owned(), topic);
        let (from, to) = (Target::Topic(old.to_owned()), Target::Topic(new.to_owned()));
        let names = |answer: &Answer| {
            answer.opens.iter().any(|id| id == old) || answer.targets().any(|it| *it == from)
        };
        self.edit_where(names, |answer| {
            for id in answer.opens.iter_mut().filter(|id| *id == old) {
                new.clone_into(id);
            }
            let targets = answer.choices.iter_mut().flat_map(|it| &mut it.to);
            for target in targets.filter(|it| **it == from) {
                target.clone_from(&to);
            }
        });
        Ok(())
    }

    /// Change some answers. Topics without them stay shared.
    fn edit_where(&mut self, chosen: impl Fn(&Answer) -> bool, change: impl Fn(&mut Answer)) {
        for topic in self.topics.values_mut() {
            if topic.answers.iter().any(&chosen) {
                let answers = Arc::make_mut(topic).answers.iter_mut();
                answers.filter(|it| chosen(it)).for_each(&change);
            }
        }
    }

    /// The greetings always stay.
    pub fn remove_topic(&mut self, id: &str) -> bool {
        id != GREETING && self.topics.remove(id).is_some()
    }

    pub fn edit_topic<R>(&mut self, id: &str, change: impl FnOnce(&mut Topic) -> R) -> Option<R> {
        Some(change(Arc::make_mut(self.topics.get_mut(id)?)))
    }

    pub fn edit_answer<R>(&mut self, id: &str, change: impl FnOnce(&mut Answer) -> R) -> Option<R> {
        let topic = self.answer(id)?.0.to_owned();
        self.edit_topic(&topic, |topic| {
            let mut answers = topic.answers.iter_mut();
            answers.find(|answer| answer.id == id).map(change)
        })?
    }

    /// Put an answer before the one at `at`, or at the end. It gets an ID of
    /// its own.
    pub fn insert_answer(
        &mut self,
        topic: &str,
        at: Option<usize>,
        mut answer: Answer,
    ) -> Option<String> {
        self.topic(topic)?;
        answer.id = self.unused_answer_id();
        let id = answer.id.clone();
        self.edit_topic(topic, |topic| {
            let at = at.unwrap_or(usize::MAX).min(topic.answers.len());
            topic.answers.insert(at, answer);
        })?;
        Some(id)
    }

    /// Replies that no conversation gets to: no choice leads to them.
    pub fn lost(&self) -> BTreeSet<String> {
        let answers: BTreeMap<&str, &Answer> = self
            .answers()
            .map(|(_, answer)| (answer.id.as_str(), answer))
            .collect();
        let mut reached: BTreeSet<&str> = BTreeSet::new();
        let first = answers.values().filter(|answer| !answer.reply);
        let mut open: Vec<&Answer> = first.copied().collect();
        while let Some(answer) = open.pop() {
            if reached.insert(&answer.id) {
                open.extend(answer.targets().filter_map(|target| match target {
                    Target::Answer(id) => answers.get(id.as_str()).copied(),
                    Target::Topic(_) => None,
                }));
            }
        }
        let lost = answers.keys().filter(|id| !reached.contains(*id));
        lost.map(|id| (*id).to_owned()).collect()
    }

    /// Take answers away, with the replies that only they led to.
    pub fn remove_answers(&mut self, ids: &BTreeSet<String>) {
        let lost = self.lost();
        self.take_answers(ids);
        self.prune(&lost);
    }

    /// Take a choice away, with the replies that only it led to.
    pub fn remove_choice(&mut self, answer: &str, choice: &str) {
        let lost = self.lost();
        self.edit_answer(answer, |answer| answer.choices.retain(|it| it.id != choice));
        self.prune(&lost);
    }

    /// Remove replies that nothing leads to any more. Those that were `lost`
    /// before stay: an author may still need them.
    fn prune(&mut self, lost: &BTreeSet<String>) {
        let gone: BTreeSet<String> = self.lost().difference(lost).cloned().collect();
        self.take_answers(&gone);
    }

    fn take_answers(&mut self, ids: &BTreeSet<String>) {
        for topic in self.topics.values_mut() {
            if topic.answers.iter().any(|answer| ids.contains(&answer.id)) {
                let answers = &mut Arc::make_mut(topic).answers;
                answers.retain(|answer| !ids.contains(&answer.id));
            }
        }
        let gone = |target: &Target| match target {
            Target::Answer(id) => ids.contains(id),
            Target::Topic(_) => false,
        };
        self.edit_where(
            |answer| answer.targets().any(gone),
            |answer| {
                let choices = answer.choices.iter_mut();
                choices.for_each(|choice| choice.to.retain(|it| !gone(it)));
            },
        );
    }

    /// Move answers of a topic together. Their order among themselves stays,
    /// and replies have no place here: the choice has their order.
    pub fn move_answers(&mut self, topic: &str, ids: &BTreeSet<String>, to: MoveTo) {
        self.edit_topic(topic, |topic| {
            let answers = &mut topic.answers;
            let asked = answers.iter().enumerate().filter(|(_, it)| !it.reply);
            let (places, mut asked): (Vec<usize>, Vec<Answer>) =
                asked.map(|(place, it)| (place, it.clone())).unzip();
            reorder(&mut asked, |answer| ids.contains(&answer.id), to);
            for (place, answer) in places.into_iter().zip(asked) {
                answers[place] = answer;
            }
        });
    }

    /// Move the places a choice leads to.
    pub fn move_targets(&mut self, answer: &str, choice: &str, chosen: &[Target], to: MoveTo) {
        self.edit_answer(answer, |answer| {
            let choices = answer.choices.iter_mut().filter(|it| it.id == choice);
            for choice in choices {
                reorder(&mut choice.to, |target| chosen.contains(target), to);
            }
        });
    }

    /// Move a choice among the others of its answer.
    pub fn move_choice(&mut self, answer: &str, choice: &str, to: MoveTo) {
        self.edit_answer(answer, |answer| {
            reorder(&mut answer.choices, |it| it.id == choice, to);
        });
    }

    fn unused_answer_id(&self) -> String {
        loop {
            let random = Uuid::new_v4().simple().to_string();
            let id = format!("a{}", &random[..6]);
            if self.answer(&id).is_none() {
                return id;
            }
        }
    }
}

impl Answer {
    /// Everything its choices lead to.
    pub fn targets(&self) -> impl Iterator<Item = &Target> {
        self.choices.iter().flat_map(|choice| &choice.to)
    }

    pub fn choice(&self, id: &str) -> Option<&Choice> {
        self.choices.iter().find(|choice| choice.id == id)
    }

    /// Add a choice without a text. The talk waits for it, so an answer that
    /// was the end is not any more. Returns the ID of the choice.
    pub fn add_choice(&mut self, to: Vec<Target>) -> String {
        let mut ids = (1..).map(|number| format!("c{number}"));
        let free = ids.find(|id| self.choice(id).is_none());
        let id = free.unwrap_or_default();
        self.choices.push(Choice {
            id: id.clone(),
            text: Text::default(),
            to,
        });
        self.then = Then::Continue;
        id
    }
}

fn reorder<T: Clone>(items: &mut Vec<T>, chosen: impl Fn(&T) -> bool, to: MoveTo) {
    match to {
        MoveTo::First => items.sort_by_key(|item| !chosen(item)),
        MoveTo::Last => items.sort_by_key(chosen),
        MoveTo::Before(at) => {
            let (above, below) = items.split_at(at.min(items.len()));
            let pick = |part: &[T], wanted: bool| -> Vec<T> {
                let part = part.iter().filter(|item| chosen(item) == wanted);
                part.cloned().collect()
            };
            let mut moved = pick(above, false);
            moved.extend(pick(items, true));
            moved.extend(pick(below, false));
            *items = moved;
        }
        MoveTo::Up => {
            for at in 1..items.len() {
                if chosen(&items[at]) && !chosen(&items[at - 1]) {
                    items.swap(at - 1, at);
                }
            }
        }
        MoveTo::Down => {
            for at in (1..items.len()).rev() {
                if chosen(&items[at - 1]) && !chosen(&items[at]) {
                    items.swap(at - 1, at);
                }
            }
        }
    }
}

/// Lines of a text as a list for every language.
mod lines {
    use super::{BTreeMap, Text};
    use serde::{Deserialize as _, Deserializer, Serialize as _, Serializer};

    pub fn serialize<S: Serializer>(text: &Text, serializer: S) -> Result<S::Ok, S::Error> {
        let languages = text.iter();
        let lines = languages.map(|(language, text)| (language, text.lines().collect()));
        lines
            .collect::<BTreeMap<&str, Vec<&str>>>()
            .serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Text, D::Error> {
        let lines = BTreeMap::<String, Vec<String>>::deserialize(deserializer)?;
        let mut text = Text::default();
        for (language, lines) in lines {
            text.set(&language, lines.join("\n"));
        }
        Ok(text)
    }
}

/// IDs are parts of Fluent keys, so they use few letters and never `-`.
pub fn valid_id(id: &str) -> bool {
    id.len() <= ID_LENGTH
        && id.starts_with(|first: char| first.is_ascii_lowercase())
        && id
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
}

/// An ID made of a name, different from those that are taken.
pub fn slug(name: &str, taken: impl Fn(&str) -> bool) -> String {
    let mut id = String::new();
    for letter in name.to_lowercase().chars() {
        if letter.is_ascii_alphanumeric() {
            id.push(letter);
        } else if letter.is_alphabetic() {
            id.push_str(latin(letter));
        } else if !id.is_empty() && !id.ends_with('_') {
            id.push('_');
        }
        if id.len() >= 40 {
            break;
        }
    }
    let id = id.trim_matches('_');
    let id = if id.starts_with(|first: char| first.is_ascii_lowercase()) {
        id.to_owned()
    } else if id.is_empty() {
        "topic".to_owned()
    } else {
        format!("t_{id}")
    };
    if !taken(&id) {
        return id;
    }
    let mut numbered = (2..).map(|number| format!("{id}_{number}"));
    numbered.find(|id| !taken(id)).unwrap_or(id)
}

fn latin(letter: char) -> &'static str {
    match letter {
        'а' => "a",
        'б' => "b",
        'в' => "v",
        'г' | 'ґ' => "g",
        'д' => "d",
        'е' | 'ё' | 'э' | 'є' => "e",
        'ж' => "zh",
        'з' => "z",
        'и' | 'й' | 'ы' | 'і' | 'ї' => "i",
        'к' => "k",
        'л' => "l",
        'м' => "m",
        'н' => "n",
        'о' => "o",
        'п' => "p",
        'р' => "r",
        'с' => "s",
        'т' => "t",
        'у' => "u",
        'ф' => "f",
        'х' => "h",
        'ц' => "ts",
        'ч' => "ch",
        'ш' => "sh",
        'щ' => "sch",
        'ю' => "yu",
        'я' => "ya",
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(topics: &Topics, topic: &str) -> Vec<String> {
        let topic = topics.topic(topic).into_iter();
        topic
            .flat_map(|topic| topic.answers.iter().map(|answer| answer.id.clone()))
            .collect()
    }

    #[test]
    fn answers_move_together_and_stop_at_the_ends() -> Result<(), IdError> {
        let mut topics = Topics::default();
        topics.add_topic("harbor", Topic::default())?;
        topics.edit_topic("harbor", |topic| {
            topic.answers = ["a", "b", "c", "d"]
                .map(|id| Answer {
                    id: id.into(),
                    ..Answer::default()
                })
                .into();
        });
        let chosen = BTreeSet::from(["b".to_owned(), "d".to_owned()]);
        let mut moved = |to| {
            topics.move_answers("harbor", &chosen, to);
            ids(&topics, "harbor").concat()
        };
        assert_eq!(moved(MoveTo::Up), "badc");
        assert_eq!(moved(MoveTo::Up), "bdac");
        assert_eq!(moved(MoveTo::Up), "bdac");
        assert_eq!(moved(MoveTo::Down), "abdc");
        assert_eq!(moved(MoveTo::Last), "acbd");
        assert_eq!(moved(MoveTo::First), "bdac");
        assert_eq!(moved(MoveTo::Before(3)), "abdc");
        assert_eq!(moved(MoveTo::Before(2)), "abdc");
        assert_eq!(moved(MoveTo::Before(9)), "acbd");
        // A reply keeps its place, whatever moves around it.
        topics.edit_answer("c", |answer| answer.reply = true);
        topics.move_answers("harbor", &chosen, MoveTo::First);
        assert_eq!(ids(&topics, "harbor").concat(), "bcda");
        Ok(())
    }

    #[test]
    fn a_reply_goes_with_the_last_choice_that_leads_to_it() -> Result<(), IdError> {
        let mut topics = Topics::default();
        topics.add_topic("harbor", Topic::default())?;
        let answer = |id: &str, reply: bool, to: &[&str]| Answer {
            id: id.into(),
            reply,
            choices: to
                .iter()
                .map(|to| Choice {
                    id: format!("to_{to}"),
                    to: vec![Target::Answer((*to).to_owned())],
                    ..Choice::default()
                })
                .collect(),
            ..Answer::default()
        };
        // "b" and "c" lead to each other, and "lost" waits for a choice.
        let answers = vec![
            answer("a", false, &["b"]),
            answer("b", true, &["c", "a"]),
            answer("c", true, &["b", "d"]),
            answer("d", false, &[]),
            answer("lost", true, &[]),
        ];
        topics.edit_topic("harbor", |topic| topic.answers = answers);
        assert_eq!(topics.lost(), BTreeSet::from(["lost".to_owned()]));

        let mut one = topics.clone();
        one.remove_choice("b", "to_c");
        assert_eq!(ids(&one, "harbor").concat(), "abdlost");
        let mut one = topics.clone();
        one.remove_answers(&BTreeSet::from(["a".to_owned()]));
        assert_eq!(ids(&one, "harbor").concat(), "dlost");
        let mut one = topics;
        one.remove_answers(&BTreeSet::from(["d".to_owned()]));
        assert_eq!(ids(&one, "harbor").concat(), "abclost");
        let choice = one.answer("c").and_then(|(_, it)| it.choice("to_d"));
        assert_eq!(choice.map(|choice| choice.to.len()), Some(0));
        Ok(())
    }

    #[test]
    fn a_new_id_reaches_the_answers_that_open_the_topic() -> Result<(), IdError> {
        let mut topics = Topics::default();
        topics.add_topic("harbor", Topic::default())?;
        let opens = Answer {
            opens: vec!["harbor".into()],
            choices: vec![Choice {
                to: vec![Target::Topic("harbor".into())],
                ..Choice::default()
            }],
            ..Answer::default()
        };
        let id = topics.insert_answer(GREETING, None, opens);
        assert_eq!(
            topics.rename_topic("harbor", "greeting"),
            Err(IdError::Taken("greeting".into()))
        );
        topics.rename_topic("harbor", "docks")?;
        let answer = id.and_then(|id| topics.answer(&id).map(|(_, answer)| answer.clone()));
        let answer = answer.unwrap_or_default();
        assert_eq!(answer.opens, ["docks"]);
        let targets: Vec<&Target> = answer.targets().collect();
        assert_eq!(targets, [&Target::Topic("docks".into())]);
        assert!(topics.rename_topic("docks", QUEST).is_err());
        assert!(topics.rename_topic(GREETING, "hello").is_err());
        assert!(!topics.remove_topic(GREETING));
        Ok(())
    }

    #[test]
    fn a_name_in_any_language_makes_an_id() {
        let free = |_: &str| false;
        assert_eq!(slug("Old lighthouse!", free), "old_lighthouse");
        assert_eq!(slug("Старый маяк", free), "starii_mayak");
        assert_eq!(slug("3 bells", free), "t_3_bells");
        assert_eq!(slug("港", free), "topic");
        assert_eq!(slug("Bell", |id| id == "bell" || id == "bell_2"), "bell_3");
        assert!(valid_id("old_lighthouse") && !valid_id("old-lighthouse") && !valid_id("3"));
    }
}
