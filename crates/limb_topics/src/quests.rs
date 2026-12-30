//! Quests of the journal. The engine wants them declared in the facts of the
//! project, so a quest that begins in a topics file is added there on save.

use std::collections::{BTreeMap, BTreeSet};

use limb_gameplay::{FactsCatalog, JournalGroupDefinition};

/// The facts of a project with the quests of one topics file. `own` has the
/// key of the title for every quest, and all of them start with `prefix`: a
/// quest with such a title that is not in `own` was deleted. Returns None
/// when nothing has to change.
///
/// Only the lines of these quests change. The file is written by people, so
/// their comments and their order stay.
pub fn declare(
    source: &str,
    prefix: &str,
    own: &BTreeMap<String, String>,
) -> Result<Option<String>, String> {
    let now: FactsCatalog = ron::from_str(source).map_err(|error| error.to_string())?;
    let mut wanted = now.clone();
    let gone: BTreeSet<String> = now
        .journal
        .iter()
        .filter(|(id, group)| group.title.starts_with(prefix) && !own.contains_key(*id))
        .map(|(id, _)| id.clone())
        .collect();
    wanted.journal.retain(|id, _| !gone.contains(id));
    for (id, title) in own {
        let group = || JournalGroupDefinition {
            title: title.clone(),
        };
        wanted.journal.entry(id.clone()).or_insert_with(group);
    }
    if wanted == now {
        return Ok(None);
    }
    let mut text = source.to_owned();
    for id in &gone {
        text = without(&text, &line(id, &now.journal[id].title));
    }
    let new = wanted.journal.iter();
    let new = new.filter(|(id, _)| !now.journal.contains_key(*id));
    let new: String = new
        .map(|(id, group)| format!("        {}\n", line(id, &group.title)))
        .collect();
    if !new.is_empty() {
        text = with(&text, &new);
    }
    let read: Result<FactsCatalog, _> = ron::from_str(&text);
    if read.is_ok_and(|read| read == wanted) {
        return Ok(Some(text));
    }
    let names = |ids: Vec<&String>| format!("{ids:?}");
    Err(format!(
        "its journal is written in an unusual way. Add {} and remove {} by hand",
        names(
            own.keys()
                .filter(|id| !now.journal.contains_key(*id))
                .collect()
        ),
        names(gone.iter().collect()),
    ))
}

fn line(id: &str, title: &str) -> String {
    format!("{id:?}: (title: {title:?}),")
}

/// Lines after the bracket that opens the journal, or a journal of its own.
fn with(source: &str, lines: &str) -> String {
    let code = blank(source);
    let journal = code.match_indices("journal").find_map(|(at, word)| {
        let rest = code[at + word.len()..].trim_start().strip_prefix(':')?;
        let rest = rest.trim_start().strip_prefix('{')?;
        Some(code.len() - rest.len())
    });
    if let Some(at) = journal {
        let (before, after) = source.split_at(at);
        let after = after.strip_prefix('\n').unwrap_or(after);
        let gap = if after.trim_start_matches(' ').starts_with('}') {
            format!("    {}", after.trim_start_matches(' '))
        } else {
            after.to_owned()
        };
        return format!("{before}\n{lines}{gap}");
    }
    let Some(end) = code.rfind(')') else {
        return source.to_owned();
    };
    let (before, after) = source.split_at(end);
    let before = before.trim_end();
    let comma = if code[..before.len()].ends_with([',', '(']) {
        ""
    } else {
        ","
    };
    format!("{before}{comma}\n    journal: {{\n{lines}    }},\n{after}")
}

fn without(source: &str, line: &str) -> String {
    let lines = source.split_inclusive('\n');
    lines.filter(|it| it.trim() != line).collect()
}

/// The source with spaces in place of comments and texts, so that a search
/// finds only code. Every byte stays where it was.
fn blank(source: &str) -> String {
    let mut code = String::with_capacity(source.len());
    let mut rest = source;
    while let Some(first) = rest.chars().next() {
        let length = if rest.starts_with("//") {
            rest.find('\n').unwrap_or(rest.len())
        } else if rest.starts_with("/*") {
            rest.find("*/").map_or(rest.len(), |at| at + 2)
        } else if first == '"' {
            let mut escaped = false;
            let end = rest[1..].find(|letter| {
                let ends = letter == '"' && !escaped;
                escaped = letter == '\\' && !escaped;
                ends
            });
            end.map_or(rest.len(), |at| at + 2)
        } else {
            code.push(first);
            rest = &rest[first.len_utf8()..];
            continue;
        };
        code.extend(std::iter::repeat_n(' ', length));
        rest = &rest[length..];
    }
    code
}

#[cfg(test)]
mod tests {
    use super::*;

    fn own(ids: &[&str]) -> BTreeMap<String, String> {
        let title = |id: &str| format!("topics-port-quest-{id}");
        ids.iter().map(|id| ((*id).to_owned(), title(id))).collect()
    }

    #[test]
    fn a_quest_is_added_and_removed_and_comments_stay() -> Result<(), String> {
        let prefix = "topics-port-quest-";
        for source in [
            "(version: 1, facts: {}, speaker: {}, journal: {})\n",
            "(version: 1)",
            "(\n    version: 1, // journal: {\n    facts: {\n        \"journal: {\": Bool(true),\n    },\n)\n",
            "(\n    version: 1,\n    // The main story.\n    journal: {\n        \"bell\": (title: \"bell-title\"),\n    },\n)\n",
        ] {
            let more = declare(source, prefix, &own(&["light", "gulls"]))?.ok_or("no change")?;
            let read: FactsCatalog = ron::from_str(&more).map_err(|error| error.to_string())?;
            assert_eq!(read.journal["light"].title, "topics-port-quest-light");
            assert!(read.journal.contains_key("gulls"), "{more}");
            let comments = |text: &str| text.matches("//").count();
            assert_eq!(comments(&more), comments(source));
            assert_eq!(declare(&more, prefix, &own(&["light", "gulls"]))?, None);

            let less = declare(&more, prefix, &own(&["gulls"]))?.ok_or("no change")?;
            let read: FactsCatalog = ron::from_str(&less).map_err(|error| error.to_string())?;
            assert!(!read.journal.contains_key("light"));
            assert_eq!(read.journal.contains_key("bell"), source.contains("bell"));
        }
        let odd = "(version: 1, journal: {\"old\": (title: \"topics-port-quest-old\")})";
        assert!(declare(odd, prefix, &own(&[])).is_err());
        Ok(())
    }
}
