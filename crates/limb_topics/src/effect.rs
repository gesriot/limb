//! Effects that fit into a row of fields. Everything else stays an expression
//! that is written by hand.

use limb_gameplay::{Fact, JournalStatus};

use crate::{
    Subject,
    condition::{literal, unquoted, written},
    quoted,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Assign {
    #[default]
    Set,
    Add,
    Subtract,
}

impl Assign {
    pub const ALL: [Self; 3] = [Self::Set, Self::Add, Self::Subtract];

    pub fn source(self) -> &'static str {
        match self {
            Self::Set => "=",
            Self::Add => "+=",
            Self::Subtract => "-=",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum EffectRow {
    /// A fact or something the speaker remembers.
    Assign(Subject, Assign, Fact),
    Journal {
        group: String,
        /// The key of the text.
        key: String,
    },
    Status(String, JournalStatus),
    Give(String, u32),
    Take(String, u32),
    /// The speaker never says this answer again.
    Close(String),
    /// Something only the game can do.
    Event(String),
}

impl EffectRow {
    /// None when the effect says more than a row can.
    pub fn parse(source: &str) -> Option<Self> {
        let source = source.trim();
        if let Some((name, arguments)) = call(source) {
            let text = |at: usize| unquoted(arguments.get(at)?.trim());
            let count = || arguments.get(1)?.trim().parse().ok().filter(|it| *it > 0);
            let wanted = if matches!(name, "close" | "event") {
                1
            } else {
                2
            };
            if arguments.len() != wanted {
                return None;
            }
            return Some(match name {
                "close" => Self::Close(text(0)?),
                "event" => Self::Event(text(0)?),
                "journal" => Self::Journal {
                    group: text(0)?,
                    key: text(1)?,
                },
                "journal_status" => Self::Status(text(0)?, JournalStatus::parse(&text(1)?)?),
                "give_item" => Self::Give(text(0)?, count()?),
                "take_item" => Self::Take(text(0)?, count()?),
                _ => return None,
            });
        }
        let at = outside(source, |letter| letter == '=')?;
        let (left, assign) = match source[..at].chars().next_back()? {
            '+' => (&source[..at - 1], Assign::Add),
            '-' => (&source[..at - 1], Assign::Subtract),
            _ => (&source[..at], Assign::Set),
        };
        let subject = Subject::parse(left)?;
        let target = matches!(subject, Subject::Fact(_) | Subject::Memory(_));
        let value = literal(source[at + 1..].trim())?;
        let suits = assign == Assign::Set || matches!(value, Fact::Number(_));
        (target && suits).then_some(Self::Assign(subject, assign, value))
    }

    pub fn source(&self) -> String {
        let two = |name: &str, first: &str, second: &str| {
            format!("{name}({}, {})", quoted(first), quoted(second))
        };
        match self {
            Self::Assign(subject, assign, value) => {
                let subject = subject.source();
                format!("{subject} {} {}", assign.source(), written(value))
            }
            Self::Journal { group, key } => two("journal", group, key),
            Self::Status(group, status) => two("journal_status", group, status_name(*status)),
            Self::Give(item, count) => format!("give_item({}, {count})", quoted(item)),
            Self::Take(item, count) => format!("take_item({}, {count})", quoted(item)),
            Self::Close(answer) => format!("close({})", quoted(answer)),
            Self::Event(name) => format!("event({})", quoted(name)),
        }
    }
}

pub fn status_name(status: JournalStatus) -> &'static str {
    let names = ["active", "done", "failed"].into_iter();
    let mut found = names.filter(|name| JournalStatus::parse(name) == Some(status));
    found.next().unwrap_or("active")
}

/// The place of a letter outside of quotes.
fn outside(source: &str, wanted: impl Fn(char) -> bool) -> Option<usize> {
    let mut in_text = false;
    let mut escaped = false;
    for (at, letter) in source.char_indices() {
        match letter {
            _ if escaped => escaped = false,
            '\\' if in_text => escaped = true,
            '"' => in_text = !in_text,
            _ if !in_text && wanted(letter) => return Some(at),
            _ => {}
        }
    }
    None
}

/// `name(first, second)` and nothing after it.
fn call(source: &str) -> Option<(&str, Vec<&str>)> {
    let open = outside(source, |letter| letter == '(')?;
    let name = source[..open].trim();
    let mut rest = source[open + 1..].strip_suffix(')')?;
    if name == "fact" || outside(rest, |letter| matches!(letter, '(' | ')')).is_some() {
        return None;
    }
    let mut arguments = Vec::new();
    while let Some(comma) = outside(rest, |letter| letter == ',') {
        arguments.push(&rest[..comma]);
        rest = &rest[comma + 1..];
    }
    arguments.push(rest);
    Some((name, arguments))
}

#[cfg(test)]
mod tests {
    use limb_gameplay::Effect;

    use super::*;

    #[test]
    fn a_row_writes_what_it_reads() {
        for source in [
            "fact(\"light.stage\") = 10",
            "fact(\"name = (x), \\\"y\\\"\") = \"a, b)\"",
            "fact(\"light.on\") = true",
            "mem.trust += 5",
            "mem.trust -= 2.5",
            "journal(\"light\", \"topics-a-journal-1\")",
            "journal_status(\"light\", \"done\")",
            "give_item(\"coin\", 30)",
            "take_item(\"coin\", 1)",
            "close(\"a12\")",
            "event(\"bell (big), rings\")",
        ] {
            assert!(Effect::parse(source).is_ok(), "{source}");
            let row = EffectRow::parse(source).map(|row| row.source());
            assert_eq!(row.as_deref(), Some(source));
        }
    }

    #[test]
    fn what_a_row_cannot_show_stays_an_expression() {
        for source in [
            "mem.trust += mem.luck",
            "give_item(\"coin\", mem.luck)",
            "give_item(\"coin\", 0)",
            "journal(\"light\")",
            "mem.trust",
            "speaker.role = \"smith\"",
            "mem.name += \"a\"",
            "",
        ] {
            assert_eq!(EffectRow::parse(source), None, "{source}");
        }
    }
}
