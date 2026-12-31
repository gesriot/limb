//! How a conversation runs. A game and the test talk of the editor use the
//! same code.

use std::collections::{BTreeMap, BTreeSet};

use limb_gameplay::{
    Clock, Effect, EvalContext, Expr, Fact, Facts, FactsCatalog, ItemCatalog, Reference,
};

use crate::{Answer, Choice, GREETING, Kind, Link, Linker, Target, Then, Topic, Topics};

/// What a conversation has to know about the game.
pub struct Host<'a> {
    pub state: EvalContext<'a>,
    /// Answers this speaker does not say any more.
    pub closed: &'a BTreeSet<String>,
    /// Topics the player has heard of, by ID.
    pub known: &'a BTreeSet<String>,
}

/// Topics that are ready to be asked about. Conditions are read once.
pub struct Library {
    topics: Topics,
    /// By the ID of the answer.
    rules: BTreeMap<String, Rule>,
    /// What has to hold for a whole topic, by its ID.
    asked: BTreeMap<String, Conditions>,
    args: BTreeMap<String, Expr>,
    linker: Linker,
}

/// None when one of them cannot be read: then they never hold.
type Conditions = Option<Vec<Expr>>;

fn read(conditions: &[String]) -> Conditions {
    conditions.iter().map(|it| Expr::parse(it).ok()).collect()
}

fn hold(conditions: Option<&Conditions>, state: &EvalContext<'_>) -> bool {
    // A property that the speaker lacks is no match and no error.
    let holds = |condition: &Expr| matches!(condition.eval(state), Ok(Fact::Bool(true)));
    let conditions = conditions.and_then(Option::as_ref);
    conditions.is_some_and(|all| all.iter().all(holds))
}

/// Where one answer is, and its conditions.
struct Rule {
    topic: String,
    place: usize,
    conditions: Conditions,
}

/// Something a speaker says.
#[derive(Clone, Debug)]
pub struct Line {
    pub topic: String,
    pub answer: Answer,
    /// To be carried out in this order, each one after the one before.
    pub effects: Vec<Effect>,
}

#[derive(Clone, Debug, Default)]
pub struct Conversation {
    choices: Vec<Choice>,
    /// Set when it is over: an end, or a dialogue graph that goes on.
    end: Option<Then>,
}

impl Library {
    /// `language` is the one the player reads: links depend on it.
    pub fn new(topics: Topics, language: &str) -> Self {
        let rules = topics.topics().flat_map(|(id, topic)| {
            let answers = topic.answers.iter().enumerate();
            answers.map(move |(place, answer)| {
                let rule = Rule {
                    topic: id.to_owned(),
                    place,
                    conditions: read(&answer.conditions),
                };
                (answer.id.clone(), rule)
            })
        });
        let args = topics.args.iter();
        let asked = topics.topics();
        Self {
            rules: rules.collect(),
            asked: asked
                .map(|(id, topic)| (id.to_owned(), read(&topic.conditions)))
                .collect(),
            args: args
                .filter_map(|(name, source)| Some((name.clone(), Expr::parse(source).ok()?)))
                .collect(),
            linker: Linker::new(&topics, language),
            topics,
        }
    }

    pub fn topics(&self) -> &Topics {
        &self.topics
    }

    /// Values for texts. A value the speaker does not have is left out.
    pub fn args(&self, state: &EvalContext<'_>) -> BTreeMap<String, Fact> {
        let args = self.args.iter();
        args.filter_map(|(name, value)| Some((name.clone(), value.eval(state).ok()?)))
            .collect()
    }

    fn fits(&self, host: &Host<'_>, answer: &Answer) -> bool {
        let rule = self.rules.get(&answer.id);
        let conditions = rule.map(|rule| &rule.conditions);
        !host.closed.contains(&answer.id) && hold(conditions, &host.state)
    }

    /// The first answer of a topic that fits, from the top.
    fn answer(&self, host: &Host<'_>, topic: &str) -> Option<&Answer> {
        if !hold(self.asked.get(topic), &host.state) {
            return None;
        }
        let mut answers = self.topics.topic(topic)?.answers.iter();
        answers.find(|answer| !answer.reply && self.fits(host, answer))
    }

    /// An answer by its ID, with the topic it belongs to.
    pub fn find(&self, id: &str) -> Option<(&str, &Answer)> {
        let rule = self.rules.get(id)?;
        let answer = self.topics.topic(&rule.topic)?.answers.get(rule.place)?;
        Some((&rule.topic, answer))
    }

    /// What follows a choice: the first place it leads to that fits.
    fn after(&self, host: &Host<'_>, choice: &Choice) -> Option<(&str, &Answer)> {
        choice.to.iter().find_map(|target| match target {
            Target::Answer(id) => self.find(id).filter(|(_, answer)| self.fits(host, answer)),
            Target::Topic(id) => {
                let (id, _) = self.topics.shared().get_key_value(id)?;
                Some((id, self.answer(host, id)?))
            }
        })
    }

    /// Whether this speaker has something to say about a topic.
    pub fn answers(&self, host: &Host<'_>, topic: &str) -> bool {
        let found = self.topics.topic(topic);
        found.is_some_and(|topic| topic.kind == Kind::Topic) && self.answer(host, topic).is_some()
    }

    /// Topics named in a text that this speaker can go on about. The player
    /// has heard of them now.
    pub fn links(&self, host: &Host<'_>, text: &str) -> Vec<Link> {
        let mut links = self.linker.find(text);
        links.retain(|link| self.answers(host, &link.topic));
        links
    }

    /// A line the game asks for by the name of its list.
    pub fn call(&self, host: &Host<'_>, topic: &str) -> Option<Line> {
        self.answer(host, topic).map(|answer| line(topic, answer))
    }

    /// Start to talk. Somebody without a greeting does not talk.
    pub fn greet(&self, host: &Host<'_>) -> Option<(Conversation, Line)> {
        let mut talk = Conversation::default();
        let line = talk.say(GREETING, self.answer(host, GREETING)?);
        Some((talk, line))
    }

    /// Go on after an answer that was said before, as in a loaded game.
    /// `replied` means that the player has picked one of its choices, and no
    /// place it leads to fitted.
    pub fn resume(&self, answer: &str, replied: bool) -> Option<Conversation> {
        let mut talk = Conversation::default();
        talk.go_on(self.find(answer)?.1);
        if replied {
            talk.choices.clear();
        }
        Some(talk)
    }
}

fn line(topic: &str, answer: &Answer) -> Line {
    let effects = answer.effects.iter();
    Line {
        topic: topic.to_owned(),
        effects: effects
            .filter_map(|source| Effect::parse(source).ok())
            .collect(),
        answer: answer.clone(),
    }
}

impl Conversation {
    /// What the player can ask about now.
    pub fn topics(&self, library: &Library, host: &Host<'_>) -> Vec<String> {
        let known = host.known.iter();
        known
            .filter(|id| library.answers(host, id))
            .cloned()
            .collect()
    }

    /// The replies to pick from. While there are any, the topics wait.
    pub fn choices(&self) -> &[Choice] {
        &self.choices
    }

    pub fn end(&self) -> Option<&Then> {
        self.end.as_ref()
    }

    pub fn ask(&mut self, library: &Library, host: &Host<'_>, topic: &str) -> Option<Line> {
        if self.end.is_some() || !self.choices.is_empty() || !library.answers(host, topic) {
            return None;
        }
        Some(self.say(topic, library.answer(host, topic)?))
    }

    /// Pick a reply. None when no place it leads to fits.
    pub fn choose(&mut self, library: &Library, host: &Host<'_>, choice: &str) -> Option<Line> {
        let at = self.choices.iter().position(|it| it.id == choice)?;
        let choice = self.choices.swap_remove(at);
        self.choices.clear();
        let (topic, answer) = library.after(host, &choice)?;
        Some(self.say(topic, answer))
    }

    fn say(&mut self, topic: &str, answer: &Answer) -> Line {
        self.go_on(answer);
        line(topic, answer)
    }

    /// What an answer leaves to the player.
    fn go_on(&mut self, answer: &Answer) {
        if answer.then == Then::Continue {
            self.choices.clone_from(&answer.choices);
        } else {
            self.end = Some(answer.then.clone());
        }
    }
}

/// Who could say an answer at some time. Only conditions that are about
/// nothing but the speaker count. It is worth keeping when many people are
/// asked about.
pub struct Wanted(Conditions);

impl Wanted {
    /// The topic is None when its own conditions are known to hold.
    pub fn new(topic: Option<&Topic>, answer: &Answer) -> Self {
        let topic = topic.filter(|_| !answer.reply);
        let mut all = topic.map_or(Vec::new(), |topic| topic.conditions.clone());
        all.extend_from_slice(&answer.conditions);
        Self(read(&all).map(|mut all| {
            all.retain(is_about_speaker);
            all
        }))
    }

    /// Nobody fits a broken condition.
    pub fn fits(&self, props: &BTreeMap<String, Fact>) -> bool {
        let Some(conditions) = &self.0 else {
            return false;
        };
        let nothing = Nothing::default();
        let state = nothing.with(props);
        let mut conditions = conditions.iter();
        conditions.all(|it| matches!(it.eval(&state), Ok(Fact::Bool(true))))
    }
}

pub(crate) fn is_about_speaker(condition: &Expr) -> bool {
    let mut speaker = false;
    let mut other = false;
    condition.visit_references(|reference| match reference {
        Reference::Speaker(_) => speaker = true,
        _ => other = true,
    });
    speaker && !other
}

/// A game where nothing has happened.
#[derive(Default)]
struct Nothing {
    facts: Facts,
    catalog: FactsCatalog,
    items: ItemCatalog,
    clock: Clock,
    visits: BTreeMap<String, u64>,
    memory: BTreeMap<String, Fact>,
}

impl Nothing {
    fn with<'a>(&'a self, speaker: &'a BTreeMap<String, Fact>) -> EvalContext<'a> {
        EvalContext {
            facts: &self.facts,
            catalog: &self.catalog,
            items: &self.items,
            player: None,
            player_equipment: None,
            clock: &self.clock,
            speaker,
            memory: &self.memory,
            visits: &self.visits,
        }
    }
}
