//! Conditions that fit into a row of fields: a subject, a comparison and a
//! value. Everything else stays an expression that is written by hand.

use limb_gameplay::Fact;

/// What a condition looks at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Subject {
    Fact(String),
    /// What the speaker remembers about the player.
    Memory(String),
    /// A property of the speaker.
    Speaker(String),
    /// How many times the player has heard an answer from this speaker.
    Visits(String),
    /// How many of an item the player has.
    Item(String),
    /// Whether the player wears an item.
    Equipped(String),
}

impl Subject {
    pub fn parse(source: &str) -> Option<Self> {
        let source = source.trim();
        let dotted = |prefix: &str| {
            let name = source.strip_prefix(prefix)?.trim_start();
            let name = name.strip_prefix('.')?.trim();
            // A name that is not chosen yet is no reason to lose the row.
            (name.is_empty() || is_name(name)).then(|| name.to_owned())
        };
        let called = |prefix: &str| {
            let inside = source.strip_prefix(prefix)?.trim_start();
            let inside = inside.strip_prefix('(')?.strip_suffix(')')?;
            unquoted(inside.trim())
        };
        None.or_else(|| dotted("speaker").map(Self::Speaker))
            .or_else(|| dotted("mem").map(Self::Memory))
            .or_else(|| called("fact").map(Self::Fact))
            .or_else(|| called("visits").map(Self::Visits))
            .or_else(|| called("item").map(Self::Item))
            .or_else(|| called("equipped").map(Self::Equipped))
    }

    pub fn source(&self) -> String {
        match self {
            Self::Speaker(name) => format!("speaker.{name}"),
            Self::Memory(name) => format!("mem.{name}"),
            Self::Fact(name) => format!("fact({})", quoted(name)),
            Self::Visits(name) => format!("visits({})", quoted(name)),
            Self::Item(name) => format!("item({})", quoted(name)),
            Self::Equipped(name) => format!("equipped({})", quoted(name)),
        }
    }

    pub fn name(&self) -> &str {
        match self {
            Self::Speaker(name)
            | Self::Memory(name)
            | Self::Fact(name)
            | Self::Visits(name)
            | Self::Item(name)
            | Self::Equipped(name) => name,
        }
    }

    /// The same kind of subject with another name.
    pub fn named(&self, name: String) -> Self {
        match self {
            Self::Speaker(_) => Self::Speaker(name),
            Self::Memory(_) => Self::Memory(name),
            Self::Fact(_) => Self::Fact(name),
            Self::Visits(_) => Self::Visits(name),
            Self::Item(_) => Self::Item(name),
            Self::Equipped(_) => Self::Equipped(name),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Compare {
    #[default]
    Equal,
    NotEqual,
    Less,
    AtMost,
    More,
    AtLeast,
}

impl Compare {
    pub const ALL: [Self; 6] = [
        Self::Equal,
        Self::NotEqual,
        Self::Less,
        Self::AtMost,
        Self::More,
        Self::AtLeast,
    ];

    pub fn source(self) -> &'static str {
        match self {
            Self::Equal => "==",
            Self::NotEqual => "!=",
            Self::Less => "<",
            Self::AtMost => "<=",
            Self::More => ">",
            Self::AtLeast => ">=",
        }
    }

    /// Texts and flags have no order.
    pub fn suits(self, value: &Fact) -> bool {
        matches!(value, Fact::Number(_)) || matches!(self, Self::Equal | Self::NotEqual)
    }
}

/// `subject compare value`.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub subject: Subject,
    pub compare: Compare,
    pub value: Fact,
}

impl Row {
    /// None when the expression says more than a row can.
    pub fn parse(source: &str) -> Option<Self> {
        let flag = |subject, value| Self {
            subject,
            compare: Compare::Equal,
            value: Fact::Bool(value),
        };
        let source = source.trim();
        if let Some(rest) = source.strip_prefix("not ") {
            return Some(flag(Subject::parse(rest)?, false));
        }
        let Some((at, compare)) = operator(source) else {
            return Some(flag(Subject::parse(source)?, true));
        };
        let value = literal(source[at + compare.source().len()..].trim())?;
        compare.suits(&value).then_some(())?;
        Some(Self {
            subject: Subject::parse(&source[..at])?,
            compare,
            value,
        })
    }

    pub fn source(&self) -> String {
        let subject = self.subject.source();
        match (&self.value, self.compare) {
            (Fact::Bool(true), Compare::Equal) | (Fact::Bool(false), Compare::NotEqual) => subject,
            (Fact::Bool(_), _) => format!("not {subject}"),
            (value, compare) => format!("{subject} {} {}", compare.source(), written(value)),
        }
    }
}

/// A subject that has one of several values, or none of them. These are rows
/// joined with `or`, or rows with `!=` joined with `and`.
#[derive(Clone, Debug, PartialEq)]
pub struct OneOf {
    pub subject: Subject,
    pub not: bool,
    pub values: Vec<Fact>,
}

impl OneOf {
    pub fn parse(source: &str) -> Option<Self> {
        let (parts, not) = match split(source, " or ") {
            parts if parts.len() > 1 => (parts, Some(false)),
            _ => match split(source, " and ") {
                parts if parts.len() > 1 => (parts, Some(true)),
                parts => (parts, None),
            },
        };
        let rows: Option<Vec<Row>> = parts.into_iter().map(Row::parse).collect();
        let rows = rows?;
        let first = rows.first()?.clone();
        let not = not.unwrap_or(first.compare == Compare::NotEqual);
        let compare = if not {
            Compare::NotEqual
        } else {
            Compare::Equal
        };
        // Flags have one other value, so there is nothing to choose from.
        let same = |row: &Row| {
            row.subject == first.subject
                && row.compare == compare
                && (rows.len() == 1 || !matches!(row.value, Fact::Bool(_)))
        };
        rows.iter().all(same).then(|| Self {
            subject: first.subject.clone(),
            not,
            values: rows.iter().map(|row| row.value.clone()).collect(),
        })
    }

    /// None when no value is left: then the subject does not matter.
    pub fn source(&self) -> Option<String> {
        let (compare, word) = match self.not {
            true => (Compare::NotEqual, " and "),
            false => (Compare::Equal, " or "),
        };
        let rows = self.values.iter().map(|value| {
            let row = Row {
                subject: self.subject.clone(),
                compare,
                value: value.clone(),
            };
            row.source()
        });
        let rows: Vec<String> = rows.collect();
        (!rows.is_empty()).then(|| rows.join(word))
    }
}

/// Parts of a source between words that are not in quotes.
fn split<'a>(source: &'a str, word: &str) -> Vec<&'a str> {
    let mut parts = Vec::new();
    let mut from = 0;
    let mut in_text = false;
    let mut escaped = false;
    for (at, letter) in source.char_indices() {
        match letter {
            _ if escaped => escaped = false,
            '\\' if in_text => escaped = true,
            '"' => in_text = !in_text,
            ' ' if !in_text && at >= from && source[at..].starts_with(word) => {
                parts.push(&source[from..at]);
                from = at + word.len();
            }
            _ => {}
        }
    }
    parts.push(&source[from..]);
    parts
}

/// The first comparison outside of quotes.
fn operator(source: &str) -> Option<(usize, Compare)> {
    let mut in_text = false;
    let mut escaped = false;
    for (at, letter) in source.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match letter {
            '\\' if in_text => escaped = true,
            '"' => in_text = !in_text,
            '=' | '!' | '<' | '>' if !in_text => {
                let rest = &source[at..];
                let mut found = Compare::ALL.into_iter();
                let long = found
                    .clone()
                    .find(|it| it.source().len() == 2 && rest.starts_with(it.source()));
                let any = || found.find(|it| rest.starts_with(it.source()));
                return Some((at, long.or_else(any)?));
            }
            _ => {}
        }
    }
    None
}

pub(crate) fn literal(source: &str) -> Option<Fact> {
    if let "true" | "false" = source {
        return Some(Fact::Bool(source == "true"));
    }
    if source.starts_with('"') {
        return unquoted(source).map(Fact::String);
    }
    let numeric = |c: char| c.is_ascii_digit() || matches!(c, '+' | '-' | '.' | 'e' | 'E');
    let number = source.chars().all(numeric).then(|| source.parse().ok())??;
    f64::is_finite(number).then_some(Fact::Number(number))
}

/// A value as an expression has it.
pub(crate) fn written(value: &Fact) -> String {
    match value {
        Fact::Bool(value) => value.to_string(),
        Fact::Number(value) => value.to_string(),
        Fact::String(value) => quoted(value),
    }
}

pub fn quoted(text: &str) -> String {
    let mut quoted = String::from("\"");
    for letter in text.chars() {
        match letter {
            '"' | '\\' => quoted.extend(['\\', letter]),
            '\n' => quoted.push_str("\\n"),
            _ => quoted.push(letter),
        }
    }
    quoted.push('"');
    quoted
}

/// The text between quotes, when the source is one string and nothing else.
pub(crate) fn unquoted(source: &str) -> Option<String> {
    let inside = source.strip_prefix('"')?.strip_suffix('"')?;
    let mut escaped = false;
    for letter in inside.chars() {
        match letter {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            '"' => return None,
            _ => {}
        }
    }
    if escaped {
        return None;
    }
    ron::from_str(source).ok()
}

fn is_name(name: &str) -> bool {
    let mut letters = name.chars();
    letters
        .next()
        .is_some_and(|first| first == '_' || first.is_alphabetic())
        && letters.all(|letter| letter == '_' || letter.is_alphanumeric())
}

#[cfg(test)]
mod tests {
    use limb_gameplay::Expr;

    use super::*;

    #[test]
    fn several_values_are_one_condition() {
        for (source, not, count) in [
            ("speaker.race == \"elf or not\"", false, 1),
            (
                "speaker.race == \"a\" or speaker.race == \"b or c\"",
                false,
                2,
            ),
            (
                "speaker.race != \"a\" and speaker.race != \"b\" and speaker.race != \"c\"",
                true,
                3,
            ),
            ("item(\"rope\") == 1 or item(\"rope\") == 3", false, 2),
            ("not speaker.rich", false, 1),
        ] {
            assert!(limb_gameplay::Expr::parse(source).is_ok(), "{source}");
            let one = OneOf::parse(source);
            let read = one.as_ref().map(|one| (one.not, one.values.len()));
            assert_eq!(read, Some((not, count)), "{source}");
            assert_eq!(one.and_then(|one| one.source()).as_deref(), Some(source));
        }
        for source in [
            "speaker.race == \"a\" or speaker.role == \"b\"",
            "speaker.race == \"a\" and speaker.race == \"b\"",
            "speaker.race != \"a\" or speaker.race != \"b\"",
            "speaker.rich or not speaker.rich",
            "mem.trust > 1",
        ] {
            assert_eq!(OneOf::parse(source), None, "{source}");
        }
    }
    #[test]
    fn a_row_writes_what_it_reads() {
        for source in [
            "fact(\"bell.restored\")",
            "not fact(\"bell.restored\")",
            "mem.trust >= 45",
            "speaker.role == \"guard\"",
            "speaker.name != \"O\\\"Neil \\\\ маяк < 3\"",
            "visits(\"a12\") < 1",
            "item(\"rope\") > 2.5",
            "not equipped(\"hood\")",
            "fact(\"time.hour\") <= -6",
        ] {
            assert!(Expr::parse(source).is_ok(), "{source}");
            let row = Row::parse(source).map(|row| row.source());
            assert_eq!(row.as_deref(), Some(source));
        }
        for unfinished in ["mem.", "not mem.", "mem. >= 1", "speaker. == \"a\""] {
            let row = Row::parse(unfinished).map(|row| row.source());
            assert_eq!(row.as_deref(), Some(unfinished));
        }
        let loose = Row::parse(" fact( \"a\" )==true ").map(|row| row.source());
        assert_eq!(loose.as_deref(), Some("fact(\"a\")"));
    }

    #[test]
    fn what_a_row_cannot_show_stays_an_expression() {
        for source in [
            "mem.a > 1 and mem.b > 2",
            "fact(\"a\") == true or true",
            "fact(\"a\") == fact(\"b\")",
            "fact(\"a\") == \"x\" or fact(\"b\") == \"y\"",
            "not (mem.a or mem.b)",
            "mem.a or mem.b",
            "1 < mem.a",
            "speaker.role < \"guard\"",
            "",
        ] {
            assert_eq!(Row::parse(source), None, "{source}");
        }
    }
}
