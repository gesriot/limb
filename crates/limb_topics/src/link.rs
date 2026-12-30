//! Topics named inside texts. The player clicks them to ask further, and
//! learns new topics from them.

use std::{collections::HashMap, ops::Range};

use crate::{Kind, Topics};

/// A name can have an ending this long in a text: "bell" is in "bells", and
/// "маяк" in "маяками".
const ENDING: usize = 3;

/// A place in a text that names a topic.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    /// In bytes.
    pub range: Range<usize>,
    /// The ID of the topic.
    pub topic: String,
}

/// Finds names of topics in one language.
///
/// A name counts as whole words, and the last one can have an ending. Where
/// that is wrong, the topic lists the forms of its name: then these forms
/// count, letter for letter. Of two names that overlap the longer one wins.
#[derive(Clone, Debug, Default)]
pub struct Linker {
    /// By the first letter.
    names: HashMap<char, Vec<Name>>,
}

#[derive(Clone, Debug)]
struct Name {
    letters: Vec<char>,
    topic: String,
    ending: usize,
}

impl Linker {
    pub fn new(topics: &Topics, language: &str) -> Self {
        let mut linker = Self::default();
        for (id, topic) in topics.of(Kind::Topic) {
            let forms = topic.forms.get(language);
            if forms.trim().is_empty() {
                linker.add(id, topic.name.get(language), ENDING);
            } else {
                linker.add(id, topic.name.get(language), 0);
                for form in forms.lines() {
                    linker.add(id, form, 0);
                }
            }
        }
        linker
    }

    fn add(&mut self, topic: &str, name: &str, ending: usize) {
        let letters: Vec<char> = name.trim().chars().map(lower).collect();
        if let Some(first) = letters.first() {
            // An ending makes sense only after a letter: "No. 3" has none.
            let last = letters.last().is_some_and(|last| last.is_alphabetic());
            self.names.entry(*first).or_default().push(Name {
                topic: topic.to_owned(),
                ending: if last { ending } else { 0 },
                letters,
            });
        }
    }

    /// Links in the order of the text.
    pub fn find(&self, text: &str) -> Vec<Link> {
        let letters: Vec<(usize, char)> = text
            .char_indices()
            .map(|(at, letter)| (at, lower(letter)))
            .collect();
        let in_word = |at: usize| letters.get(at).is_some_and(|it| it.1.is_alphanumeric());
        let mut found: Vec<(Range<usize>, &Name)> = Vec::new();
        for start in 0..letters.len() {
            if start > 0 && in_word(start - 1) && in_word(start) {
                continue;
            }
            for name in self.names.get(&letters[start].1).into_iter().flatten() {
                let end = start + name.letters.len();
                let same = letters.get(start..end).is_some_and(|part| {
                    let mut pairs = part.iter().zip(&name.letters);
                    pairs.all(|(letter, name)| letter.1 == *name)
                });
                let ending = (end..).take_while(|at| in_word(*at)).take(ENDING + 1);
                if same && ending.count() <= name.ending {
                    let ends = (end..).find(|at| !in_word(*at)).unwrap_or(end);
                    // A name that ends in a sign, like "Who?", has no ending.
                    let ends = if in_word(end - 1) { ends } else { end };
                    found.push((start..ends, name));
                }
            }
        }
        found.sort_by_key(|(range, _)| (std::cmp::Reverse(range.len()), range.start));
        let mut links: Vec<(Range<usize>, &Name)> = Vec::new();
        for (range, name) in found {
            if links
                .iter()
                .all(|(taken, _)| range.end <= taken.start || taken.end <= range.start)
            {
                links.push((range, name));
            }
        }
        links.sort_by_key(|(range, _)| range.start);
        let byte = |index: usize| letters.get(index).map_or(text.len(), |(at, _)| *at);
        links
            .into_iter()
            .map(|(range, name)| Link {
                range: byte(range.start)..byte(range.end),
                topic: name.topic.clone(),
            })
            .collect()
    }
}

/// One letter for one letter, so places in the text stay the same.
fn lower(letter: char) -> char {
    let mut lower = letter.to_lowercase();
    match (lower.next(), lower.next()) {
        (Some(lower), None) => lower,
        _ => letter,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{IdError, Text, Topic};

    fn found(names: &[(&str, &str)], text: &str) -> Result<Vec<String>, IdError> {
        let mut topics = Topics::default();
        for (number, (name, forms)) in names.iter().enumerate() {
            let topic = Topic {
                name: Text::new("ru", *name),
                forms: Text::new("ru", *forms),
                ..Topic::default()
            };
            topics.add_topic(&format!("t{number}"), topic)?;
        }
        let links = Linker::new(&topics, "ru").find(text);
        assert!(Linker::new(&topics, "en").find(text).is_empty());
        Ok(links
            .into_iter()
            .map(|link| format!("{}={}", &text[link.range], link.topic))
            .collect())
    }

    #[test]
    fn a_name_is_found_with_its_endings_and_nowhere_else() -> Result<(), IdError> {
        let text = "Bells! (bell) vanbell bellflower, «Bell»";
        assert_eq!(
            found(&[("bell", "")], text)?,
            ["Bells=t0", "bell=t0", "Bell=t0"]
        );
        let text = "У маяка, над маяками. Маяковский";
        assert_eq!(found(&[("Маяк", "")], text)?, ["маяка=t0", "маяками=t0"]);
        assert_eq!(found(&[("No. 3", "")], "no. 3, no. 35")?, ["no. 3=t0"]);
        assert_eq!(found(&[("İstanbul", "")], "To İstanbul")?, ["İstanbul=t0"]);
        Ok(())
    }

    #[test]
    fn listed_forms_count_letter_for_letter() -> Result<(), IdError> {
        let car = [("car", "cars")];
        assert_eq!(found(&car, "car, card, cars")?, ["car=t0", "cars=t0"]);
        let old = [("старый маяк", "старого маяка\nстарому маяку")];
        let text = "Старый маяк. До старого маяка. К маяку";
        assert_eq!(found(&old, text)?, ["Старый маяк=t0", "старого маяка=t0"]);
        Ok(())
    }

    #[test]
    fn the_longer_of_two_names_wins() -> Result<(), IdError> {
        let names = [
            ("harbor", ""),
            ("harbor master", ""),
            ("master of ships", ""),
        ];
        let text = "Ask the harbor master of ships. The harbor master!";
        assert_eq!(
            found(&names, text)?,
            ["harbor=t0", "master of ships=t2", "harbor master=t1"]
        );
        Ok(())
    }
}
