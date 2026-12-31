//! Looks for mistakes an author can make without noticing.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use limb_gameplay::{
    Effect, Expr, ExpressionError, ExpressionTypes, FactType, FactsCatalog, Reference,
};

use crate::{
    Answer, Catalog, EffectRow, GREETING, Kind, Linker, OneOf, Row, Subject, Target, Text, Then,
    Topic, Topics, files, fluent,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    pub topic: String,
    /// The ID of the answer, when it is about one.
    pub answer: Option<String>,
    pub severity: Severity,
    pub message: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    /// The game will not do what is written.
    Error,
    /// Worth a look.
    Warning,
    /// A text is missing in another language than the first one.
    Translation,
}

type Found = Vec<(Severity, String)>;

/// Look through the topics of a file.
pub fn check(topics: &Topics, catalog: &Catalog) -> Vec<Problem> {
    let speakers = catalog.speakers(topics);
    let checker = Checker {
        topics,
        catalog,
        facts: catalog.facts_with(topics),
        answers: topics.answers().map(|(_, it)| it.id.clone()).collect(),
        props: speakers
            .into_iter()
            .filter_map(|(name, values)| Some((name, FactType::of(values.first()?))))
            .collect(),
        lost: topics.lost(),
        named: named(topics, catalog),
    };
    let mut problems = Vec::new();
    for (id, topic) in topics.topics() {
        let mut add = |answer: Option<&str>, found: Found| {
            problems.extend(found.into_iter().map(|(severity, message)| Problem {
                topic: id.to_owned(),
                answer: answer.map(str::to_owned),
                severity,
                message,
            }));
        };
        add(None, checker.topic(id, topic));
        for answer in &topic.answers {
            add(Some(&answer.id), checker.answer(answer));
            if topic.kind == Kind::Call && !answer.choices.is_empty() {
                let message = "a script asks for it, so nobody sees the choices".to_owned();
                add(Some(&answer.id), vec![(Severity::Error, message)]);
            }
        }
        for (answer, message) in hidden(topics, topic) {
            add(Some(&answer), vec![(Severity::Warning, message)]);
        }
    }
    for (quest, keys) in files::quest_entries(topics) {
        let used = files::journal_entries(topics);
        for key in keys.iter().filter(|key| !used.contains_key(*key)) {
            let text = topics.journal().get(key);
            let text = text.map_or("", |it| it.shown(catalog.default_language()));
            problems.push(Problem {
                topic: GREETING.to_owned(),
                answer: None,
                severity: Severity::Warning,
                message: format!("quest {quest}: no answer writes {:?}", start(text)),
            });
        }
    }
    for (name, source) in &topics.args {
        let mut found = Vec::new();
        checker.expression(source, None, &mut found);
        problems.extend(found.into_iter().map(|(severity, message)| Problem {
            topic: GREETING.to_owned(),
            answer: None,
            severity,
            message: format!("the value ${name}: {message}"),
        }));
    }
    problems
}

/// Topics the player can hear of: named in a text, or an answer leads there.
fn named(topics: &Topics, catalog: &Catalog) -> BTreeSet<String> {
    let mut named: BTreeSet<String> = topics
        .answers()
        .flat_map(|(_, answer)| {
            let topics = answer.targets().filter_map(|target| match target {
                Target::Topic(id) => Some(id),
                Target::Answer(_) => None,
            });
            answer.opens.iter().chain(topics).cloned()
        })
        .collect();
    for language in &catalog.languages {
        let linker = Linker::new(topics, language);
        // A call is no conversation: nobody can ask back.
        let calls = |id: &str| topics.topic(id).is_some_and(|it| it.kind == Kind::Call);
        for (topic, answer) in topics.answers().filter(|(id, _)| !calls(id)) {
            let links = linker.find(answer.text.get(language)).into_iter();
            named.extend(links.map(|link| link.topic).filter(|it| it != topic));
        }
    }
    named
}

/// Answers that nobody gets to: one above them is always said. It is told
/// once, at the answer that hides the others.
fn hidden(topics: &Topics, topic: &Topic) -> Vec<(String, String)> {
    // The answers to a question, and the places every choice leads to.
    let asked = topic.answers.iter().filter(|answer| !answer.reply);
    let choices = topic.answers.iter().flat_map(|answer| &answer.choices);
    let replies = choices.map(|choice| {
        let answers = choice.to.iter().map(|target| match target {
            Target::Answer(id) => topics.answer(id).map(|(_, answer)| answer),
            Target::Topic(_) => None,
        });
        answers.collect()
    });
    let mut found: Vec<(String, String)> = Vec::new();
    for list in std::iter::once(asked.map(Some).collect::<Vec<_>>()).chain(replies) {
        let always = |answer: &Option<&Answer>| {
            answer.is_some_and(|it| it.conditions.is_empty() && !closes(it))
        };
        let hiding = list.iter().position(always);
        if let Some((at, Some(answer))) = hiding.map(|at| (at, list[at]))
            && at + 1 < list.len()
            && !found.iter().any(|(id, _)| *id == answer.id)
        {
            let hides = list.len() - at - 1;
            let message =
                format!("it has no conditions, so nobody gets to what is below it: {hides}");
            found.push((answer.id.clone(), message));
        }
    }
    found
}

/// An answer that closes itself is said once and hides nothing after that.
fn closes(answer: &Answer) -> bool {
    answer.effects.iter().any(|effect| {
        let mut closes = false;
        if let Ok(effect) = Effect::parse(effect) {
            effect.visit_references(|reference| {
                closes |= reference == Reference::Close(&answer.id);
            });
        }
        closes
    })
}

fn start(text: &str) -> String {
    let mut start: String = text.chars().take(30).collect();
    if start.len() < text.len() {
        start.push('…');
    }
    start
}

struct Checker<'a> {
    topics: &'a Topics,
    catalog: &'a Catalog,
    facts: FactsCatalog,
    answers: BTreeSet<String>,
    props: BTreeMap<String, FactType>,
    named: BTreeSet<String>,
    lost: BTreeSet<String>,
}

impl Checker<'_> {
    fn topic(&self, id: &str, topic: &Topic) -> Found {
        let mut found = Vec::new();
        if topic.answers.is_empty() {
            let message = match topic.kind {
                Kind::Greeting => "without a greeting nobody talks",
                Kind::Topic | Kind::Call => "it has no answers",
            };
            found.push((Severity::Warning, message.to_owned()));
        }
        for condition in &topic.conditions {
            self.expression(condition, Some(FactType::Bool), &mut found);
        }
        if topic.kind != Kind::Topic {
            return found;
        }
        self.text(&topic.name, "the topic has no name", true, &mut found);
        if !self.named.contains(id) {
            let message = "the player never hears of it: no text names it and no answer opens it";
            found.push((Severity::Warning, message.to_owned()));
        }
        for language in &self.catalog.languages {
            let name = topic.name.get(language).trim().to_lowercase();
            let others = self.topics.of(Kind::Topic).take_while(|(it, _)| *it != id);
            for (other, same) in others {
                if !name.is_empty() && same.name.get(language).trim().to_lowercase() == name {
                    let message = format!("{other:?} has the same name");
                    found.push((Severity::Warning, message));
                }
            }
        }
        found
    }

    /// `needed` is false where a sound can stand for the text.
    fn text(&self, text: &Text, missing: &str, needed: bool, found: &mut Found) {
        let languages = &self.catalog.languages;
        for (number, language) in languages.iter().enumerate() {
            let source = text.get(language);
            if source.trim().is_empty() {
                if needed && number == 0 {
                    found.push((Severity::Warning, missing.to_owned()));
                } else if needed && !text.is_empty() {
                    let message = format!("{missing} in the language {language}");
                    found.push((Severity::Translation, message));
                }
                continue;
            }
            match fluent::check(source) {
                Ok(values) => {
                    for value in values {
                        if !self.topics.args.contains_key(&value) {
                            let message =
                                format!("the text ({language}) uses ${value}, which has no value");
                            found.push((Severity::Error, message));
                        }
                    }
                }
                Err(error) => {
                    found.push((Severity::Error, format!("the text ({language}), {error}")));
                }
            }
            if let Some(name) = percent_name(source) {
                let message = format!(
                    "the text ({language}) shows %{name} as it is. A value is written \
                     {{ ${name} }}, and Values tells what it is"
                );
                found.push((Severity::Warning, message));
            }
        }
    }

    fn answer(&self, answer: &Answer) -> Found {
        let mut found = Vec::new();
        let silent = answer.sound.is_some();
        self.text(&answer.text, "it has no text", !silent, &mut found);
        for condition in &answer.conditions {
            self.expression(condition, Some(FactType::Bool), &mut found);
        }
        for effect in &answer.effects {
            self.effect(effect, &mut found);
        }
        for id in &answer.opens {
            let known = self.topics.topic(id);
            if known.is_none_or(|topic| topic.kind != Kind::Topic) {
                found.push((
                    Severity::Error,
                    format!("it opens {id:?}, which is no topic"),
                ));
            }
        }
        if self.lost.contains(&answer.id) {
            let message = "no choice leads to it, so nobody says it".to_owned();
            found.push((Severity::Warning, message));
        }
        for choice in &answer.choices {
            self.text(&choice.text, "a choice has no text", true, &mut found);
            let text = start(choice.text.shown(self.catalog.default_language()));
            if choice.to.is_empty() {
                let message = format!("nothing follows the choice {text:?}");
                found.push((Severity::Warning, message));
            }
            for target in &choice.to {
                let (known, id) = match target {
                    Target::Answer(id) => (self.answers.contains(id), id),
                    Target::Topic(id) => (self.topics.topic(id).is_some(), id),
                };
                if !known {
                    let message = format!("the choice {text:?} leads to {id:?}, which is gone");
                    found.push((Severity::Error, message));
                }
            }
        }
        if answer.then != Then::Continue && !answer.choices.is_empty() {
            let message = "the conversation ends here, so nobody sees the choices".to_owned();
            found.push((Severity::Error, message));
        }
        if let Then::Dialogue(path) = &answer.then
            && !self.catalog.dialogues.contains(path)
        {
            found.push((Severity::Error, format!("there is no dialogue {path:?}")));
        }
        if let Some(sound) = &answer.sound
            && !self.catalog.sounds.contains(sound)
        {
            found.push((Severity::Error, format!("there is no sound {sound:?}")));
        }
        found
    }

    fn expression(&self, source: &str, expected: Option<FactType>, found: &mut Found) {
        let checked = Expr::parse(source).and_then(|expression| {
            let mut types = self.types();
            expression.check(&mut types, expected).map(drop)
        });
        self.explain(source, checked.err(), found);
    }

    fn effect(&self, source: &str, found: &mut Found) {
        let effect = match Effect::parse(source) {
            Ok(effect) => effect,
            Err(error) => return self.explain(source, Some(error), found),
        };
        self.explain(source, effect.check(&mut self.types()).err(), found);
        if let Some((_, key)) = effect.journal_entry() {
            match self.topics.journal().get(key) {
                Some(text) => self.text(text, "a journal entry has no text", true, found),
                None => {
                    let language = self.catalog.default_language();
                    if self.catalog.text(language, key).is_none() {
                        let message = "a journal entry has no text".to_owned();
                        found.push((Severity::Warning, message));
                    }
                }
            }
        }
    }

    fn types(&self) -> ExpressionTypes<'_> {
        let types = ExpressionTypes::new(&self.facts, &self.answers);
        let types = types.with_items(&self.catalog.items);
        if self.props.is_empty() {
            types
        } else {
            types.with_speaker(&self.props)
        }
    }

    fn explain(&self, source: &str, error: Option<ExpressionError>, found: &mut Found) {
        if let Some(missing) = unnamed(source).filter(|_| error.is_some()) {
            found.push((Severity::Error, format!("a row is not finished: {missing}")));
            return;
        }
        found.extend(error.map(|error| match error {
            ExpressionError::Syntax { offset, message } => {
                let before = source.get(..offset).unwrap_or(source).trim();
                let place = match before.is_empty() {
                    true => "at the beginning".to_owned(),
                    false => format!("after {before:?}"),
                };
                (Severity::Error, format!("{source}: {message} {place}"))
            }
            ExpressionError::UnknownMemory(name) => (
                Severity::Error,
                format!(
                    "{source}: the project does not know the memory {name:?}. Add it to facts.ron"
                ),
            ),
            ExpressionError::UnknownSpeaker(name) => (
                Severity::Warning,
                format!("nobody in the scenes has the property {name:?}"),
            ),
            ExpressionError::UnknownNode(id) => (
                Severity::Error,
                format!("{source}: there is no answer {id:?}"),
            ),
            error => (Severity::Error, format!("{source}: {error}")),
        }));
    }
}

/// What is still to be chosen in a row of fields that was just added.
fn unnamed(source: &str) -> Option<&'static str> {
    let effect = || match EffectRow::parse(source)? {
        EffectRow::Assign(subject, ..) => Some(subject),
        EffectRow::Give(item, _) | EffectRow::Take(item, _) => Some(Subject::Item(item)),
        _ => None,
    };
    let subject = Row::parse(source).map(|row| row.subject);
    let subject = subject.or_else(|| OneOf::parse(source).map(|one| one.subject));
    let subject = subject.or_else(effect)?;
    subject.name().is_empty().then_some(match subject {
        Subject::Fact(_) => "choose a fact",
        Subject::Memory(_) => "choose what the speaker remembers",
        Subject::Speaker(_) => "choose a property of the speaker",
        Subject::Visits(_) => "choose an answer",
        Subject::Item(_) | Subject::Equipped(_) => "choose an item",
    })
}

/// A name after a percent sign: other editors write values like that.
fn percent_name(text: &str) -> Option<&str> {
    text.split('%').skip(1).find_map(|rest| {
        let end = rest.find(|c: char| !c.is_ascii_alphanumeric() && c != '_');
        let name = &rest[..end.unwrap_or(rest.len())];
        name.starts_with(|c: char| c.is_ascii_alphabetic())
            .then_some(name)
    })
}

/// Which problems a list shows first, by topic.
pub fn worst(problems: &[Problem]) -> HashMap<&str, Severity> {
    let mut worst = HashMap::new();
    for problem in problems {
        let severity = worst
            .entry(problem.topic.as_str())
            .or_insert(problem.severity);
        *severity = problem.severity.min(*severity);
    }
    worst
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Choice, IdError};

    fn said(id: &str) -> Answer {
        Answer {
            id: id.into(),
            text: Text::new("en", "text"),
            ..Answer::default()
        }
    }

    fn found(answers: Vec<Answer>) -> Result<Vec<String>, IdError> {
        let mut topics = Topics::default();
        topics.edit_topic(GREETING, |topic| topic.answers = vec![said("hello")]);
        let topic = Topic {
            name: Text::new("en", "bell"),
            answers,
            ..Topic::default()
        };
        topics.add_topic("bell", topic)?;
        topics.edit_answer("hello", |answer| answer.opens = vec!["bell".into()]);
        let mut catalog = Catalog {
            languages: vec!["en".into()],
            ..Catalog::default()
        };
        let person = crate::Person {
            props: [("role".into(), limb_gameplay::Fact::String("smith".into()))].into(),
            ..Default::default()
        };
        catalog.people.insert("Mira".into(), person);
        catalog
            .facts
            .facts
            .insert("rung".into(), limb_gameplay::Fact::Bool(false));
        let problems = check(&topics, &catalog);
        Ok(problems.into_iter().map(|it| it.message).collect())
    }

    #[test]
    fn a_clean_topic_has_no_problems() -> Result<(), IdError> {
        let special = Answer {
            conditions: vec!["fact(\"rung\")".into(), "speaker.role == \"smith\"".into()],
            effects: vec!["fact(\"rung\") = false".into()],
            choices: vec![Choice {
                id: "yes".into(),
                text: Text::new("en", "Yes"),
                to: vec![Target::Answer("b".into()), Target::Answer("a".into())],
            }],
            ..said("a")
        };
        let reply = Answer {
            reply: true,
            conditions: vec!["fact(\"rung\")".into()],
            ..said("b")
        };
        assert_eq!(
            found(vec![special, reply, said("c")])?,
            Vec::<String>::new()
        );
        Ok(())
    }

    #[test]
    fn mistakes_are_found() -> Result<(), IdError> {
        let one = |change: fn(&mut Answer)| {
            let mut answer = said("a");
            change(&mut answer);
            found(vec![answer]).map(|found| found.join("|"))
        };
        for (change, part) in [
            (
                (|it| it.conditions = vec!["fact(\"rang\")".into()]) as fn(&mut Answer),
                "unknown fact \"rang\"",
            ),
            (|it| it.conditions = vec!["1 + ".into()], "1 + "),
            (|it| it.conditions = vec!["2".into()], "expected Bool"),
            (
                |it| it.conditions = vec!["visits(\"x\") > 1".into()],
                "no answer \"x\"",
            ),
            (
                |it| it.conditions = vec!["speaker.guild == \"a\"".into()],
                "\"guild\"",
            ),
            (
                |it| it.effects = vec!["fact(\"rung\") = 1".into()],
                "expected Bool",
            ),
            (
                |it| it.effects = vec!["journal(\"q\", \"k\")".into()],
                "journal group \"q\"",
            ),
            (|it| it.opens = vec!["greeting".into()], "no topic"),
            (|it| it.reply = true, "no choice leads to it"),
            (
                |it| it.choices = vec![Choice::default()],
                "a choice has no text",
            ),
            (|it| it.choices = vec![Choice::default()], "nothing follows"),
            (
                |it| {
                    it.choices = vec![Choice {
                        to: vec![Target::Answer("b".into())],
                        ..Choice::default()
                    }];
                },
                "which is gone",
            ),
            (|it| it.text = Text::new("en", "a {"), "the text (en)"),
            (|it| it.text = Text::new("en", "{ $who }"), "$who"),
            (|it| it.text = Text::default(), "no text"),
            (|it| it.text = Text::new("en", "Hi, %name."), "{ $name }"),
            (
                |it| it.conditions = vec!["mem.".into()],
                "choose what the speaker remembers",
            ),
            (
                |it| it.conditions = vec!["fact(\"\") >= 0".into()],
                "choose a fact",
            ),
            (
                |it| it.effects = vec!["mem. = true".into()],
                "choose what the speaker remembers",
            ),
            (
                |it| it.conditions = vec!["true and mem.".into()],
                "expected a property name after \"true and mem.\"",
            ),
            (|it| it.conditions = vec!["mem.trust".into()], "facts.ron"),
            (|it| it.then = Then::Dialogue("a".into()), "no dialogue"),
            (|it| it.sound = Some("a.ogg".into()), "no sound"),
        ] {
            let message = one(change)?;
            assert!(message.contains(part), "{part}: {message}");
        }
        Ok(())
    }

    #[test]
    fn mistakes_in_the_conditions_of_a_topic_are_found() {
        let mut topics = Topics::default();
        topics.edit_topic(GREETING, |topic| {
            topic.answers = vec![said("hello")];
            topic.conditions = vec!["fact(\"rang\")".into()];
        });
        let problems = check(&topics, &Catalog::default());
        let found = problems.iter().find(|it| it.message.contains("rang"));
        let place = found.map(|it| (it.topic.as_str(), it.answer.as_deref()));
        assert_eq!(place, Some((GREETING, None)));
    }

    #[test]
    fn nobody_can_reply_to_a_call() -> Result<(), IdError> {
        let mut topics = Topics::default();
        let mut shout = said("shout");
        shout.add_choice(vec![Target::Topic("greeting".into())]);
        let call = Topic {
            kind: Kind::Call,
            answers: vec![shout],
            ..Topic::default()
        };
        topics.add_topic("shout", call)?;
        let problems = check(&topics, &Catalog::default());
        let mut messages = problems.iter().map(|it| &it.message);
        assert!(messages.any(|it| it.contains("nobody sees the choices")));
        Ok(())
    }

    #[test]
    fn an_answer_that_hides_others_is_told_once() -> Result<(), IdError> {
        let answers = vec![said("a"), said("b"), said("c")];
        assert_eq!(
            found(answers)?,
            ["it has no conditions, so nobody gets to what is below it: 2"]
        );
        // One that closes itself leaves the way to the next.
        let once = Answer {
            effects: vec!["close(\"a\")".into()],
            ..said("a")
        };
        assert_eq!(found(vec![once, said("b")])?, Vec::<String>::new());
        Ok(())
    }

    #[test]
    fn a_topic_nobody_names_is_told() -> Result<(), IdError> {
        let mut topics = Topics::default();
        for id in ["bell", "cliff"] {
            let topic = Topic {
                name: Text::new("en", id),
                answers: vec![said(&format!("{id}_1"))],
                ..Topic::default()
            };
            topics.add_topic(id, topic)?;
        }
        topics.edit_answer("bell_1", |it| it.text.set("en", "The cliffs and the bell."));
        let catalog = Catalog {
            languages: vec!["en".into(), "ru".into()],
            ..Catalog::default()
        };
        let problems = check(&topics, &catalog);
        let unknown: Vec<_> = problems
            .iter()
            .filter(|it| it.message.contains("never hears"))
            .map(|it| it.topic.as_str())
            .collect();
        assert_eq!(unknown, ["bell"]);
        let translations = problems.iter();
        let translations = translations.filter(|it| it.severity == Severity::Translation);
        assert_eq!(translations.count(), 4);
        assert_eq!(worst(&problems)["greeting"], Severity::Warning);
        Ok(())
    }
}
