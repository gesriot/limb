//! Conditions and effects in a few words, for lists.

use limb_gameplay::Fact;
use limb_topics::{
    Answer, Assign, Catalog, Compare, EffectRow, Kind, OneOf, Row, Subject, Then, Topics,
    status_name,
};

use crate::Part;

/// What stands where an author has not written a text yet.
pub const EMPTY: &str = "not written yet";

/// Where names come from.
#[derive(Clone, Copy)]
pub struct Names<'a> {
    pub topics: &'a Topics,
    pub catalog: &'a Catalog,
    pub language: &'a str,
}

/// One line of a longer text.
pub fn one_line(text: &str) -> String {
    let line = text.chars().take(240);
    let line = line.map(|letter| if letter == '\n' { ' ' } else { letter });
    line.collect::<String>().trim().to_owned()
}

pub fn short(text: &str) -> String {
    cut(text, 24)
}

/// The beginning of a text.
pub fn cut(text: &str, letters: usize) -> String {
    let line = one_line(text);
    let mut short: String = line.chars().take(letters).collect();
    if short.len() < line.len() {
        short.truncate(short.trim_end().len());
        short.push('…');
    }
    short
}

pub fn sign(compare: Compare) -> &'static str {
    match compare {
        Compare::Equal => "=",
        Compare::NotEqual => "≠",
        Compare::Less => "<",
        Compare::AtMost => "≤",
        Compare::More => ">",
        Compare::AtLeast => "≥",
    }
}

impl<'a> Names<'a> {
    pub fn topic(&self, id: &'a str) -> &'a str {
        let Some(topic) = self.topics.topic(id) else {
            return id;
        };
        let name = topic.name.shown(self.language);
        match topic.kind {
            Kind::Greeting => "Greetings",
            Kind::Topic if !name.is_empty() => name,
            Kind::Topic | Kind::Call => id,
        }
    }

    pub fn answer(&self, id: &str) -> String {
        let answer = self.topics.answer(id);
        answer.map_or_else(
            || id.to_owned(),
            |(_, answer)| match answer.text.shown(self.language).trim() {
                "" => EMPTY.to_owned(),
                text => format!("\"{}\"", short(text)),
            },
        )
    }

    pub fn item(&self, id: &'a str) -> &'a str {
        let name = self.catalog.item_name(self.language, id);
        if name.is_empty() { id } else { name }
    }

    /// A value: a text that is a key stands for what the key means.
    pub fn value(&self, value: &'a Fact) -> String {
        match value {
            Fact::Bool(true) => "yes".to_owned(),
            Fact::Bool(false) => "no".to_owned(),
            Fact::Number(value) => value.to_string(),
            Fact::String(value) => {
                let text = self.catalog.text(self.language, value);
                text.unwrap_or(value).to_owned()
            }
        }
    }

    fn row(&self, row: &Row) -> String {
        let named = |name: &str| match (&row.value, row.compare) {
            (Fact::Bool(value), compare) if *value == (compare == Compare::Equal) => {
                name.to_owned()
            }
            (Fact::Bool(_), _) => format!("not {name}"),
            (value, compare) => format!("{name} {} {}", sign(compare), self.value(value)),
        };
        // How the most usual numbers read.
        let some = match (&row.value, row.compare) {
            (Fact::Number(0.0), Compare::More) | (Fact::Number(1.0), Compare::AtLeast) => {
                Some(true)
            }
            (Fact::Number(0.0), Compare::Equal | Compare::AtMost)
            | (Fact::Number(1.0), Compare::Less) => Some(false),
            _ => None,
        };
        match &row.subject {
            Subject::Speaker(name) => match (&row.value, row.compare) {
                (value @ Fact::String(_), Compare::Equal) => self.value(value),
                (value @ Fact::String(_), _) => format!("not {}", self.value(value)),
                _ => named(name),
            },
            Subject::Fact(name) | Subject::Memory(name) => named(name),
            Subject::Visits(id) => {
                let answer = self.answer(id);
                match some {
                    Some(true) => format!("heard {answer}"),
                    Some(false) => format!("not heard {answer}"),
                    None => named(&format!("heard {answer}")),
                }
            }
            Subject::Item(id) => {
                let item = self.item(id);
                match some {
                    Some(true) => format!("has {item}"),
                    Some(false) => format!("no {item}"),
                    None => named(item),
                }
            }
            Subject::Equipped(id) => {
                let wears = format!("wears {}", self.item(id));
                named(&wears)
            }
        }
    }

    pub fn condition(&self, source: &str) -> (Part, String) {
        match Row::parse(source) {
            Some(row) => {
                let part = match row.subject {
                    Subject::Speaker(_) => Part::Who,
                    _ => Part::When,
                };
                (part, self.row(&row))
            }
            None => match OneOf::parse(source) {
                Some(one) => self.one_of(&one),
                None => (Part::When, one_line(source)),
            },
        }
    }

    fn one_of(&self, one: &OneOf) -> (Part, String) {
        let values: Vec<String> = one.values.iter().map(|value| self.value(value)).collect();
        let (values, not) = match one.not {
            true => (values.join(", "), "not "),
            false => (values.join(" or "), ""),
        };
        match &one.subject {
            Subject::Speaker(_) => (Part::Who, format!("{not}{values}")),
            Subject::Item(id) | Subject::Equipped(id) => {
                (Part::When, format!("{} {not}{values}", self.item(id)))
            }
            Subject::Visits(id) => (
                Part::When,
                format!("heard {} {not}{values}", self.answer(id)),
            ),
            subject => (Part::When, format!("{} is {not}{values}", subject.name())),
        }
    }

    pub fn effect(&self, source: &str) -> String {
        match EffectRow::parse(source) {
            Some(EffectRow::Assign(subject, assign, value)) => {
                let name = subject.name();
                match (assign, &value) {
                    (Assign::Set, Fact::Bool(true)) => name.to_owned(),
                    (Assign::Set, Fact::Bool(false)) => format!("not {name}"),
                    _ => format!("{name} {} {}", assign.source(), self.value(&value)),
                }
            }
            Some(EffectRow::Journal { group, .. }) => format!("journal {}", self.quest(&group)),
            Some(EffectRow::Status(group, status)) => {
                format!("{} is {}", self.quest(&group), status_name(status))
            }
            Some(EffectRow::Give(item, count)) => format!("gives {count} {}", self.item(&item)),
            Some(EffectRow::Take(item, count)) => format!("takes {count} {}", self.item(&item)),
            Some(EffectRow::Close(id)) => format!("closes {}", self.answer(&id)),
            Some(EffectRow::Event(name)) => format!("event {name}"),
            None => one_line(source),
        }
    }

    /// The second line of an answer in the list.
    pub fn summary(&self, answer: &'a Answer) -> Vec<(Part, String)> {
        let conditions = answer.conditions.iter();
        let mut parts: Vec<_> = conditions.map(|source| self.condition(source)).collect();
        parts.sort_by_key(|(part, _)| *part != Part::Who);
        let mut then = |text: String| parts.push((Part::Then, text));
        for effect in &answer.effects {
            then(self.effect(effect));
        }
        for topic in &answer.opens {
            then(format!("opens {}", self.topic(topic)));
        }
        match &answer.then {
            Then::Continue if !answer.choices.is_empty() => {
                then(format!("{} choices", answer.choices.len()));
            }
            Then::Continue => {}
            Then::End => then("the end".to_owned()),
            Then::Dialogue(path) => then(format!("goes on in {path}")),
        }
        parts
    }
}
