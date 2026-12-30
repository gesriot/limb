//! Texts are Fluent patterns: `{ $name }` puts in a value, and a selector
//! picks words by number or gender. Authors write only the pattern; the keys,
//! the indents and the escapes are made here.

use std::collections::BTreeMap;

use fluent_bundle::{FluentArgs, FluentBundle, FluentResource, FluentValue};
use fluent_syntax::{ast, parser, serializer};
use limb_gameplay::Fact;
use unic_langid::LanguageIdentifier;

const HEADER: &str = "## Managed by the topics editor.\n\n";
/// A line cannot start with these: they mean something to Fluent.
const SIGNS: [char; 3] = ['[', '*', '.'];

/// Read a managed file: messages with values and nothing else.
pub fn parse(source: &str) -> Result<BTreeMap<String, String>, String> {
    let source = source.replace("\r\n", "\n");
    let resource =
        parser::parse_runtime(source.as_str()).map_err(|(_, errors)| problems(&source, &errors))?;
    let mut texts = BTreeMap::new();
    for entry in resource.body {
        let ast::Entry::Message(message) = entry else {
            return Err("only messages with values are expected here".to_owned());
        };
        let key = message.id.name.to_owned();
        if message.value.is_none() || !message.attributes.is_empty() {
            return Err(format!("{key} has to be a value without attributes"));
        }
        let pattern = pattern(message)?;
        if texts.insert(key.clone(), pattern).is_some() {
            return Err(format!("{key} is there twice"));
        }
    }
    Ok(texts)
}

/// The canonical form of a pattern, as an author sees it.
fn pattern(message: ast::Message<&str>) -> Result<String, String> {
    let key = message.id.name.to_owned();
    let source = serializer::serialize(&ast::Resource {
        body: vec![ast::Entry::Message(ast::Message {
            attributes: Vec::new(),
            comment: None,
            ..message
        })],
    });
    let pattern = source
        .strip_prefix(key.as_str())
        .and_then(|rest| rest.strip_prefix(" ="))
        .ok_or_else(|| format!("cannot read {key}"))?
        .trim_end_matches('\n');
    let lines: Vec<&str> = match pattern.strip_prefix('\n') {
        Some(lines) => lines
            .lines()
            .map(|line| line.strip_prefix("    ").unwrap_or(line))
            .collect(),
        None => vec![pattern.trim_start_matches(' ')],
    };
    let lines: Vec<String> = lines.into_iter().map(unescaped).collect();
    Ok(lines.join("\n"))
}

fn unescaped(line: &str) -> String {
    for sign in SIGNS {
        if let Some(rest) = line.strip_prefix(&format!("{{ \"{sign}\" }}")) {
            return format!("{sign}{rest}");
        }
    }
    line.to_owned()
}

/// Write a managed file. Empty texts are left out.
pub fn format<'a>(texts: impl IntoIterator<Item = (&'a str, &'a str)>) -> String {
    let mut source = HEADER.to_owned();
    for (key, text) in texts {
        if !text.trim().is_empty() {
            source.push_str(&message(key, text));
            source.push('\n');
        }
    }
    source
}

fn message(key: &str, text: &str) -> String {
    let mut source = format!("{key} =");
    if !text.contains('\n') {
        source.push(' ');
        source.push_str(text.trim());
        source.push('\n');
        return source;
    }
    // Between braces the signs are the grammar of a selector.
    let mut depth = 0;
    source.push('\n');
    for line in text.lines() {
        if !line.trim().is_empty() {
            source.push_str("    ");
            match line.chars().next() {
                Some(sign) if depth == 0 && SIGNS.contains(&sign) => {
                    source.push_str(&format!("{{ \"{sign}\" }}{}", &line[sign.len_utf8()..]));
                }
                _ => source.push_str(line),
            }
        }
        source.push('\n');
        depth += line.matches('{').count();
        depth = depth.saturating_sub(line.matches('}').count());
    }
    source
}

/// Look at a text as Fluent would. Returns the names of the values it uses.
pub fn check(text: &str) -> Result<Vec<String>, String> {
    if text.trim().is_empty() {
        return Ok(Vec::new());
    }
    let source = message("text", text);
    let resource = parser::parse_runtime(source.as_str()).map_err(|(_, errors)| {
        let Some(error) = errors.first() else {
            return String::new();
        };
        let before = source.get(..error.pos.start).unwrap_or(&source);
        // Longer texts start below their key.
        match (text.lines().count(), before.matches('\n').count()) {
            (0 | 1, _) => error.kind.to_string(),
            (lines, at) => format!("line {}: {}", at.clamp(1, lines), error.kind),
        }
    })?;
    let mut names = Vec::new();
    let mut whole = 0;
    for entry in &resource.body {
        if let ast::Entry::Message(message) = entry
            && message.attributes.is_empty()
            && let Some(pattern) = &message.value
        {
            whole += 1;
            variables(pattern, &mut names);
        }
    }
    if whole != 1 || resource.body.len() != 1 {
        return Err("this is not one text".to_owned());
    }
    names.sort();
    names.dedup();
    Ok(names)
}

fn variables(pattern: &ast::Pattern<&str>, names: &mut Vec<String>) {
    for element in &pattern.elements {
        if let ast::PatternElement::Placeable { expression } = element {
            in_expression(expression, names);
        }
    }
}

fn in_expression(expression: &ast::Expression<&str>, names: &mut Vec<String>) {
    match expression {
        ast::Expression::Inline(inline) => in_inline(inline, names),
        ast::Expression::Select { selector, variants } => {
            in_inline(selector, names);
            for variant in variants {
                variables(&variant.value, names);
            }
        }
    }
}

fn in_inline(inline: &ast::InlineExpression<&str>, names: &mut Vec<String>) {
    match inline {
        ast::InlineExpression::VariableReference { id } => names.push(id.name.to_owned()),
        ast::InlineExpression::Placeable { expression } => in_expression(expression, names),
        ast::InlineExpression::FunctionReference { arguments, .. } => {
            for argument in &arguments.positional {
                in_inline(argument, names);
            }
            for argument in &arguments.named {
                in_inline(&argument.value, names);
            }
        }
        _ => {}
    }
}

fn problems(source: &str, errors: &[parser::ParserError]) -> String {
    let lines = errors.iter().map(|error| {
        let before = source.get(..error.pos.start).unwrap_or(source);
        format!("line {}: {}", before.matches('\n').count() + 1, error.kind)
    });
    lines.collect::<Vec<_>>().join("; ")
}

/// Messages of one language, to show names and to fill in texts.
#[derive(Default)]
pub struct Messages {
    language: LanguageIdentifier,
    resources: Vec<FluentResource>,
}

impl Messages {
    pub fn new(language: LanguageIdentifier) -> Self {
        Self {
            language,
            resources: Vec::new(),
        }
    }

    /// Take the messages of a file. A broken part is left out and told.
    pub fn add(&mut self, source: String) -> Result<(), String> {
        match FluentResource::try_new(source.replace("\r\n", "\n")) {
            Ok(resource) => {
                self.resources.push(resource);
                Ok(())
            }
            Err((resource, errors)) => {
                let message = problems(resource.source(), &errors);
                self.resources.push(resource);
                Err(message)
            }
        }
    }

    fn bundle(&self) -> FluentBundle<&FluentResource> {
        let mut bundle = FluentBundle::new(vec![self.language.clone()]);
        bundle.set_use_isolating(false);
        for resource in &self.resources {
            bundle.add_resource_overriding(resource);
        }
        bundle
    }

    /// Every message that needs no values, by its key.
    pub fn plain(&self) -> BTreeMap<String, String> {
        let bundle = self.bundle();
        let keys = self.resources.iter().flat_map(FluentResource::entries);
        let texts = keys.filter_map(|entry| {
            let ast::Entry::Message(message) = entry else {
                return None;
            };
            let key = message.id.name;
            let value = bundle.get_message(key)?.value()?;
            let mut errors = Vec::new();
            let text = bundle.format_pattern(value, None, &mut errors);
            errors
                .is_empty()
                .then(|| (key.to_owned(), text.into_owned()))
        });
        texts.collect()
    }

    /// Fill in a text of an author. What cannot be filled in stays visible.
    pub fn fill(&self, text: &str, args: &BTreeMap<String, Fact>) -> String {
        const KEY: &str = "text-of-the-author";
        let Ok(resource) = FluentResource::try_new(message(KEY, text)) else {
            return text.to_owned();
        };
        let mut bundle = self.bundle();
        bundle.add_resource_overriding(&resource);
        let mut values = FluentArgs::new();
        for (name, value) in args {
            let value = match value {
                Fact::Number(number) => FluentValue::from(*number),
                Fact::String(text) => FluentValue::from(text.as_str()),
                Fact::Bool(flag) => FluentValue::from(flag.to_string()),
            };
            values.set(name.as_str(), value);
        }
        let pattern = bundle.get_message(KEY).and_then(|message| message.value());
        pattern.map_or_else(String::new, |pattern| {
            let filled = bundle.format_pattern(pattern, Some(&values), &mut Vec::new());
            filled.into_owned()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texts_come_back_as_they_were_written() -> Result<(), String> {
        let texts = [
            ("plain", "Hello, { $speaker }."),
            ("lines", "One.\n\nTwo \"quoted\" — «три».\n  Indented."),
            (
                "signs",
                "[Sighs.]\n[Leaves.]\n.hidden\n*star* and [brackets]",
            ),
            ("one-sign", "[Sighs.] Go."),
            (
                "select",
                "{ $count ->\n    [one] One coin.\n   *[other] { $count } coins.\n}",
            ),
        ];
        let source = format(texts);
        let back = parse(&source)?;
        for (key, text) in texts {
            assert_eq!(back.get(key).map(String::as_str), Some(text), "{source}");
        }
        let again = format(back.iter().map(|(key, text)| (key.as_str(), text.as_str())));
        assert_eq!(parse(&again)?, back);
        Ok(())
    }

    #[test]
    fn a_text_is_checked_and_tells_its_values() {
        let text = "{ $count ->\n   *[other] { $name } and { NUMBER($count) }\n}";
        let names = Ok(vec!["count".to_owned(), "name".to_owned()]);
        assert_eq!(check(text), names);
        assert_eq!(check("  "), Ok(Vec::new()));
        assert_eq!(check("[a]\n[b]"), Ok(Vec::new()));
        assert!(check("An { open brace").is_err_and(|error| !error.contains("line")));
        let third = check("one\ntwo\nthree } four\nfive");
        assert!(third.is_err_and(|error| error.starts_with("line 3: ")));
        assert!(check("one\n}").is_err());
    }

    #[test]
    fn values_and_other_messages_are_filled_in() -> Result<(), String> {
        let mut messages = Messages::default();
        messages.add("town = Saltmere\nbell = The bell of { town }\nask = { $who }?".into())?;
        let args = BTreeMap::from([
            ("n".to_owned(), Fact::Number(3.0)),
            ("who".to_owned(), Fact::String("Mira".into())),
        ]);
        assert_eq!(
            messages.fill("{ $who } has { $n } keys to { town }", &args),
            "Mira has 3 keys to Saltmere"
        );
        assert_eq!(messages.fill("broken {", &args), "broken {");
        let plain = messages.plain();
        assert_eq!(plain["bell"], "The bell of Saltmere");
        assert!(!plain.contains_key("ask"));
        Ok(())
    }
}
