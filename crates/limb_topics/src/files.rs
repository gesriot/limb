//! Topics in a project. The structure is `*.topics.ron` in the assets, the
//! texts are one managed .ftl file for every language.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    io::Write as _,
    path::{Path, PathBuf},
    sync::Arc,
};

use limb_assets::AssetPath;
use limb_gameplay::Effect;
use limb_project::Project;
use serde::{Deserialize, Serialize};
use tempfile::NamedTempFile;

use crate::{
    GREETING, Keys, Kind, Quest, Speakers, Text, Topic, Topics, fluent, quests, topics::QUEST,
    valid_id,
};

pub const EXTENSION: &str = ".topics.ron";
/// Where new files go.
pub const FOLDER: &str = "topics";
const VERSION: u32 = 1;

#[derive(Debug, thiserror::Error)]
pub enum FileError {
    #[error("{0} is not a topics file: its name has to end in {EXTENSION}")]
    Name(String),
    #[error("{path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("{path}: {message}")]
    Content { path: PathBuf, message: String },
}

fn io_error(path: &Path) -> impl FnOnce(io::Error) -> FileError {
    let path = path.to_owned();
    move |source| FileError::Io { path, source }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    version: u32,
    /// Values for texts: a name and an expression.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    args: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    speakers: Speakers,
    /// Keys of the journal entries of every quest.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    quests: BTreeMap<String, Vec<String>>,
    topics: BTreeMap<String, Arc<Topic>>,
}

/// The files of one document: the structure and a text file per language.
struct Paths {
    structure: PathBuf,
    texts: Vec<(String, PathBuf)>,
}

impl Paths {
    fn new(project: &Project, address: &AssetPath) -> Result<Self, FileError> {
        let path = address.to_string();
        if address.is_builtin() || path.contains(['#', ':']) || !path.ends_with(EXTENSION) {
            return Err(FileError::Name(path));
        }
        let file = Keys::new(address).file();
        let locales = project.root().join("locales");
        let texts = project.languages().iter().map(|language| {
            let language = language.to_string();
            let path = locales.join(&language).join(&file);
            (language, path)
        });
        Ok(Self {
            structure: project.assets_root().join(path),
            texts: texts.collect(),
        })
    }
}

/// Topics files of a project, in alphabetical order.
pub fn list(project: &Project) -> Vec<AssetPath> {
    assets(project, &[EXTENSION])
        .iter()
        .filter_map(|path| path.parse().ok())
        .collect()
}

/// Assets whose names end like this, with `/` between folders.
pub(crate) fn assets(project: &Project, ends: &[&str]) -> Vec<String> {
    let mut found = Vec::new();
    let mut folders = vec![project.assets_root().to_owned()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(&folder).into_iter().flatten().flatten() {
            let path = entry.path();
            // A link could lead in a circle.
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                folders.push(path);
            } else if let Ok(relative) = path.strip_prefix(project.assets_root()) {
                let parts: Option<Vec<_>> = relative.iter().map(|part| part.to_str()).collect();
                found.extend(
                    parts
                        .map(|parts| parts.join("/"))
                        .filter(|path| ends.iter().any(|end| path.ends_with(end))),
                );
            }
        }
    }
    found.sort();
    found
}

pub fn exists(project: &Project, address: &AssetPath) -> bool {
    Paths::new(project, address).is_ok_and(|paths| paths.structure.exists())
}

/// The structure, without the texts.
fn read(path: &Path) -> Result<File, FileError> {
    let source = fs::read_to_string(path).map_err(io_error(path))?;
    structure(&source).map_err(|message| FileError::Content {
        path: path.to_owned(),
        message,
    })
}

fn structure(source: &str) -> Result<File, String> {
    let file: File = ron::from_str(source).map_err(|error| error.to_string())?;
    if file.version != VERSION {
        return Err(format!("version {} is unknown", file.version));
    }
    check_ids(&file)?;
    Ok(file)
}

/// Topics without their texts, for a game that has the texts elsewhere.
pub fn parse(source: &str) -> Result<Topics, String> {
    structure(source).map(topics)
}

fn topics(file: File) -> Topics {
    let mut topics = Topics::with(file.topics);
    topics.args = file.args;
    *topics.speakers_mut() = file.speakers;
    let quests = file.quests.into_iter();
    let quests = quests.map(|(id, entries)| {
        (
            id,
            Quest {
                title: None,
                entries,
            },
        )
    });
    *topics.quests_mut() = quests.collect();
    topics
}

/// The properties of speakers that a file declares.
pub(crate) fn speakers(project: &Project, address: &AssetPath) -> Result<Speakers, FileError> {
    let paths = Paths::new(project, address)?;
    read(&paths.structure).map(|file| file.speakers)
}

pub fn open(project: &Project, address: &AssetPath) -> Result<Topics, FileError> {
    let paths = Paths::new(project, address)?;
    let mut topics = topics(read(&paths.structure)?);
    let keys = Keys::new(address);
    for (language, path) in &paths.texts {
        let source = match fs::read_to_string(path) {
            Ok(source) => source,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(io_error(path)(error)),
        };
        let texts = fluent::parse(&source).map_err(|message| FileError::Content {
            path: path.clone(),
            message,
        })?;
        fill(&mut topics, &keys, language, texts);
    }
    Ok(topics)
}

/// IDs become keys of texts, so two texts could get one key.
fn check_ids(file: &File) -> Result<(), String> {
    let mut answers = BTreeSet::new();
    let name = |id: &str| {
        if valid_id(id) {
            Ok(())
        } else {
            Err(format!("{id:?} is not an ID"))
        }
    };
    for (id, topic) in &file.topics {
        name(id)?;
        if id == QUEST {
            return Err(format!("a topic cannot have the ID {QUEST:?}"));
        }
        if (topic.kind == Kind::Greeting) != (id == GREETING) {
            return Err(format!("only {GREETING:?} holds greetings"));
        }
        for answer in &topic.answers {
            name(&answer.id)?;
            if answer.id == "name" || !answers.insert(&answer.id) {
                return Err(format!("the ID {:?} is taken", answer.id));
            }
            let mut choices = BTreeSet::new();
            for choice in &answer.choices {
                name(&choice.id)?;
                if !choices.insert(&choice.id) {
                    return Err(format!("{:?} has two choices {:?}", answer.id, choice.id));
                }
            }
        }
    }
    Ok(())
}

/// Visit every text with its key.
fn visit(topics: &mut Topics, keys: &Keys, mut visit: impl FnMut(String, &mut Text)) {
    for id in topics.shared().keys().cloned().collect::<Vec<_>>() {
        topics.edit_topic(&id, |topic| {
            if topic.kind != Kind::Greeting {
                visit(keys.name(&id), &mut topic.name);
            }
            for answer in &mut topic.answers {
                visit(keys.answer(&id, &answer.id), &mut answer.text);
                for choice in &mut answer.choices {
                    visit(keys.choice(&id, &answer.id, &choice.id), &mut choice.text);
                }
            }
        });
    }
}

fn fill(topics: &mut Topics, keys: &Keys, language: &str, mut texts: BTreeMap<String, String>) {
    visit(topics, keys, |key, text| {
        if let Some(found) = texts.remove(&key) {
            text.set(language, found);
        }
    });
    for key in quest_entries(topics).into_values().flatten() {
        if let Some(text) = texts.remove(&key) {
            let entry = topics.journal_mut().entry(key).or_default();
            entry.set(language, text);
        }
    }
    // What is left over is a title, or belongs to nobody.
    let prefix = keys.quest("");
    for (key, text) in texts {
        if let Some(id) = key.strip_prefix(&prefix) {
            let quest = topics.quests_mut().entry(id.to_owned()).or_default();
            quest.title.get_or_insert_default().set(language, text);
        }
    }
}

/// The entries of every quest: first the declared ones in their order, then
/// those that only an answer knows of.
pub fn quest_entries(topics: &Topics) -> BTreeMap<String, Vec<String>> {
    let quests = topics.quests().iter();
    let mut all: BTreeMap<String, Vec<String>> = quests
        .map(|(id, quest)| (id.clone(), quest.entries.clone()))
        .collect();
    for (key, group) in journal_entries(topics) {
        for (id, entries) in &mut all {
            if *id != group {
                entries.retain(|entry| *entry != key);
            }
        }
        let entries = all.entry(group).or_default();
        if !entries.contains(&key) {
            entries.push(key);
        }
    }
    all
}

/// Keys of the journal entries that answers write, each with its group.
pub fn journal_entries(topics: &Topics) -> BTreeMap<String, String> {
    let effects = topics.answers().flat_map(|(_, answer)| &answer.effects);
    effects
        .filter_map(|effect| {
            let effect = Effect::parse(effect).ok()?;
            let (group, key) = effect.journal_entry()?;
            Some((key.to_owned(), group.to_owned()))
        })
        .collect()
}

/// Write everything or nothing. The texts go first: a game that is running
/// sees new topics when their texts are there.
pub fn save(project: &Project, address: &AssetPath, topics: &Topics) -> Result<(), FileError> {
    let paths = Paths::new(project, address)?;
    let keys = Keys::new(address);
    let mut all: BTreeMap<String, Text> = BTreeMap::new();
    visit(&mut topics.clone(), &keys, |key, text| {
        all.insert(key, text.clone());
    });
    let entries = quest_entries(topics);
    for key in entries.values().flatten() {
        if let Some(text) = topics.journal().get(key) {
            all.insert(key.clone(), text.clone());
        }
    }
    let mut own = BTreeMap::new();
    for (id, quest) in topics.quests() {
        if let Some(title) = &quest.title {
            all.insert(keys.quest(id), title.clone());
            own.insert(id.clone(), keys.quest(id));
        }
    }
    let mut outputs = Vec::new();
    for (language, path) in paths.texts {
        let texts = all
            .iter()
            .map(|(key, text)| (key.as_str(), text.get(&language)));
        let source = fluent::format(texts);
        // A broken text would take the whole file with it.
        fluent::parse(&source).map_err(|message| FileError::Content {
            path: path.clone(),
            message: format!("{message}. The error check shows where it is"),
        })?;
        outputs.push((path, source));
    }
    let facts = project.root().join("facts.ron");
    let source = match fs::read_to_string(&facts) {
        Ok(source) => source,
        Err(error) if error.kind() == io::ErrorKind::NotFound => "(version: 1)\n".to_owned(),
        Err(error) => return Err(io_error(&facts)(error)),
    };
    let declared = quests::declare(&source, &keys.quest(""), &own);
    match declared.map_err(|message| FileError::Content {
        path: facts.clone(),
        message,
    }) {
        Ok(changed) => outputs.extend(changed.map(|source| (facts, source))),
        // Broken facts stop only somebody who has to change them.
        Err(error) if !own.is_empty() => return Err(error),
        Err(_) => {}
    }
    let file = File {
        version: VERSION,
        args: topics.args.clone(),
        speakers: topics.speakers().clone(),
        quests: entries,
        topics: topics.shared().clone(),
    };
    let style = ron::ser::PrettyConfig::new()
        .new_line("\n")
        .indentor("    ")
        .struct_names(false);
    let source = ron::ser::to_string_pretty(&file, style).map_err(|error| FileError::Content {
        path: paths.structure.clone(),
        message: error.to_string(),
    })?;
    outputs.push((paths.structure, source + "\n"));
    write_all(outputs)
}

fn write_all(outputs: Vec<(PathBuf, String)>) -> Result<(), FileError> {
    let mut staged = Vec::new();
    for (path, source) in outputs {
        let folder = path.parent().unwrap_or(Path::new("."));
        fs::create_dir_all(folder).map_err(io_error(folder))?;
        let old = match fs::read(&path) {
            Ok(old) => Some(old),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(io_error(&path)(error)),
        };
        // An unchanged file keeps its time.
        if old.as_deref() == Some(source.as_bytes()) {
            continue;
        }
        staged.push((
            stage(folder, source.as_bytes()).map_err(io_error(&path))?,
            path,
            old,
        ));
    }
    let mut written: Vec<(PathBuf, Option<Vec<u8>>)> = Vec::new();
    for (file, path, old) in staged {
        if let Err(error) = file.persist(&path) {
            for (path, old) in written.into_iter().rev() {
                // The first error is the one to tell.
                let _ = match old {
                    Some(old) => fs::write(&path, old),
                    None => fs::remove_file(&path),
                };
            }
            return Err(io_error(&path)(error.error));
        }
        written.push((path, old));
    }
    Ok(())
}

fn stage(folder: &Path, content: &[u8]) -> io::Result<NamedTempFile> {
    let mut file = NamedTempFile::new_in(folder)?;
    file.write_all(content)?;
    file.as_file().sync_all()?;
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Answer, Catalog, Choice, Then};

    type Tested = Result<(), Box<dyn std::error::Error>>;

    fn story() -> Result<Topics, crate::IdError> {
        let mut topics = Topics::default();
        topics.args.insert("speaker".into(), "speaker.name".into());
        let mut name = Text::new("en", "old lighthouse");
        name.set("ru", "старый маяк");
        let answer = Answer {
            text: Text::new(
                "en",
                "[Whispers.]\nIt is { $speaker }'s { \"{\" }secret{ \"}\" }.",
            ),
            conditions: vec!["speaker.role == \"keeper\"".into()],
            effects: vec!["journal(\"light\", \"topics-port-journal-1\")".into()],
            choices: vec![Choice {
                id: "yes".into(),
                text: Text::new("ru", "Да"),
                to: Vec::new(),
            }],
            then: Then::Dialogue("dialogues/keeper.dialogue.ron".into()),
            ..Answer::default()
        };
        let topic = Topic {
            name,
            forms: Text::new("ru", "старого маяка\nстарому маяку"),
            conditions: vec!["time.hour >= 6".into()],
            ..Topic::default()
        };
        topics.add_topic("lighthouse", topic)?;
        topics.insert_answer("lighthouse", None, answer);
        topics.insert_answer(GREETING, None, Answer::default());
        let journal = topics.journal_mut();
        for (number, text) in [(1, "The light is out."), (2, "It burns again.")] {
            let key = format!("topics-port-journal-{number}");
            journal.insert(key, Text::new("en", text));
        }
        // The second entry waits for an answer that writes it.
        let quest = Quest {
            title: Some(Text::new("en", "The keeper's secret")),
            entries: vec![
                "topics-port-journal-2".into(),
                "topics-port-journal-1".into(),
            ],
        };
        topics.quests_mut().insert("light".into(), quest);
        let guilds = ["keepers".to_owned(), "smiths".to_owned()];
        topics.speakers_mut().insert("guild".into(), guilds.into());
        Ok(topics)
    }

    #[test]
    fn a_document_comes_back_from_its_files() -> Tested {
        let folder = tempfile::tempdir()?;
        let project = Project::create(folder.path(), "Port", None)?;
        let address: AssetPath = "topics/port.topics.ron".parse()?;
        assert!(!exists(&project, &address));
        let topics = story()?;
        save(&project, &address, &topics)?;
        assert_eq!(open(&project, &address)?, topics);
        assert_eq!(list(&project), std::slice::from_ref(&address));
        // The engine and other files know the quest and the guilds now.
        let catalog = Catalog::read(&project);
        assert_eq!(catalog.warnings, Vec::<String>::new());
        assert_eq!(catalog.journal_title("en", "light"), "The keeper's secret");
        assert_eq!(catalog.topics, ["topics/port.topics.ron"]);
        assert_eq!(catalog.speakers(&Topics::default())["guild"].len(), 2);
        // Texts that nobody uses any more are dropped.
        let mut less = topics.clone();
        less.edit_topic("lighthouse", |topic| topic.answers.clear());
        less.quests_mut().clear();
        save(&project, &address, &less)?;
        assert!(Catalog::read(&project).facts.journal.is_empty());
        let texts = project.root().join("locales/en/topics-port.ftl");
        assert!(!fs::read_to_string(texts)?.contains("journal"));
        Ok(())
    }

    #[test]
    fn a_broken_text_changes_no_file() -> Tested {
        let folder = tempfile::tempdir()?;
        let project = Project::create(folder.path(), "Port", None)?;
        let address: AssetPath = "topics/port.topics.ron".parse()?;
        let topics = story()?;
        save(&project, &address, &topics)?;
        let mut broken = topics.clone();
        broken.edit_topic("lighthouse", |topic| {
            topic.name.set("en", "changed");
            topic.name.set("ru", "{");
        });
        assert!(save(&project, &address, &broken).is_err());
        assert_eq!(open(&project, &address)?, topics);
        assert!(save(&project, &"port.ron".parse()?, &topics).is_err());
        Ok(())
    }
}
