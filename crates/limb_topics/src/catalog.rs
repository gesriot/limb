//! What a project already has: facts, items, people and texts. The editor
//! offers it in lists, and the check knows what is missing.

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

use limb_assets::AssetPath;
use limb_gameplay::{Clock, Fact, FactsCatalog, ItemCatalog, JournalGroupDefinition};
use limb_project::Project;
use limb_scene::{
    PrefabInstance, PrefabOverride, SceneFile, ScriptComponent, ScriptPropValue, SerializedEntity,
};
use ron::Value;

use crate::{Answer, Keys, Speakers, Topic, Topics, Wanted, files, fluent::Messages};

/// The script property that makes somebody out of an entity.
const NAME: &str = "name";
const DIALOGUES: [&str; 2] = [files::EXTENSION, ".dialogue.ron"];
const TIMES: [&str; 3] = ["time.day", "time.hour", "time.minute"];

/// Somebody who can talk.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Person {
    /// Properties of the script: `speaker.role` and so on.
    pub props: BTreeMap<String, Fact>,
    /// The scene or prefab with this person.
    pub place: String,
    /// Topics files and dialogue graphs that the properties name. The host
    /// takes the open file out of here.
    pub dialogues: Vec<String>,
    /// The open file is for those who name it, and this person does not.
    pub elsewhere: bool,
}

impl Person {
    /// Whether an answer of the open file fits this person. The topic is None
    /// when it is known to fit them.
    pub fn could_say(&self, topic: Option<&Topic>, answer: &Answer) -> bool {
        self.says(&Wanted::new(topic, answer))
    }

    pub fn says(&self, wanted: &Wanted) -> bool {
        !self.elsewhere && wanted.fits(&self.props)
    }
}

#[derive(Clone, Default)]
pub struct Catalog {
    /// Tags of the languages, the default one first.
    pub languages: Vec<String>,
    pub facts: FactsCatalog,
    pub items: ItemCatalog,
    pub slots: Vec<String>,
    pub clock: Clock,
    /// By the tag of the entity.
    pub people: BTreeMap<String, Person>,
    /// Paths of topics files.
    pub topics: Vec<String>,
    /// Properties of speakers that topics files declare, by file. The one
    /// that is open has its own, so its host takes them out of here.
    pub declared: BTreeMap<String, Speakers>,
    /// Paths of dialogue graphs.
    pub dialogues: Vec<String>,
    pub sounds: Vec<String>,
    /// Texts of the whole project by language.
    pub messages: BTreeMap<String, Arc<Messages>>,
    pub(crate) plain: BTreeMap<String, Arc<BTreeMap<String, String>>>,
    /// What could not be read.
    pub warnings: Vec<String>,
}

impl Catalog {
    pub fn read(project: &Project) -> Self {
        let mut warnings = Vec::new();
        let mut warn = |error: String| warnings.push(error);
        let facts = FactsCatalog::read_project(project.root()).unwrap_or_else(|error| {
            warn(error.to_string());
            FactsCatalog::default()
        });
        let items = match ItemCatalog::scan(project.assets_root()) {
            Ok((items, errors)) => {
                errors.iter().for_each(|error| warn(error.to_string()));
                items
            }
            Err(error) => {
                warn(error.to_string());
                ItemCatalog::default()
            }
        };
        let default = project.default_language();
        let mut languages: Vec<_> = project.languages().to_vec();
        languages.sort_by_key(|language| language != default);
        let mut messages = BTreeMap::new();
        for language in &languages {
            let mut texts = Messages::new(language.clone());
            let folder = project.root().join("locales").join(language.to_string());
            for path in fluent_files(&folder) {
                let read = fs::read_to_string(&path).map_err(|error| error.to_string());
                if let Err(error) = read.and_then(|source| texts.add(source)) {
                    warn(format!("{}: {error}", path.display()));
                }
            }
            messages.insert(language.to_string(), Arc::new(texts));
        }
        let plain = messages.iter();
        let plain = plain.map(|(language, texts)| (language.clone(), Arc::new(texts.plain())));
        let people = people(project, &mut warn);
        let topics = files::list(project);
        let declared = topics.iter().filter_map(|address| {
            let speakers = files::speakers(project, address).ok()?;
            (!speakers.is_empty()).then(|| (address.to_string(), speakers))
        });
        Self {
            languages: languages.iter().map(ToString::to_string).collect(),
            facts,
            items,
            slots: project.equipment_slots().to_vec(),
            clock: Clock::default(),
            people,
            declared: declared.collect(),
            topics: topics.iter().map(ToString::to_string).collect(),
            dialogues: files::assets(project, &[".dialogue.ron"]),
            sounds: files::assets(project, &[".ogg", ".wav", ".mp3", ".flac"]),
            plain: plain.collect(),
            messages,
            warnings,
        }
    }

    /// The project without what this file declares: its [`Topics`] tell that
    /// themselves, with the edits that are not saved yet.
    pub fn without(mut self, address: &AssetPath) -> Self {
        self.declared.remove(&address.to_string());
        let own = Keys::new(address).quest("");
        let quests = &mut self.facts.journal;
        quests.retain(|_, quest| !quest.title.starts_with(&own));
        let own = address.to_string();
        let mut people = self.people.values();
        let is_named = people.any(|person| person.dialogues.contains(&own));
        for person in self.people.values_mut() {
            person.elsewhere = is_named && !person.dialogues.contains(&own);
            person.dialogues.retain(|path| *path != own);
        }
        self
    }

    /// The first language of the project.
    pub fn default_language(&self) -> &str {
        self.languages.first().map_or("en", String::as_str)
    }

    /// The text of a key elsewhere in the project, in this language or in the
    /// default one.
    pub fn text(&self, language: &str, key: &str) -> Option<&str> {
        let find = |language: &str| self.plain.get(language)?.get(key).map(String::as_str);
        find(language).or_else(|| find(self.default_language()))
    }

    /// How somebody is called. A property can be the key of a text.
    pub fn person_name<'a>(&'a self, language: &str, person: &'a str) -> &'a str {
        match self.people.get(person).and_then(|it| it.props.get(NAME)) {
            Some(Fact::String(name)) => self.text(language, name).unwrap_or(name),
            _ => person,
        }
    }

    pub fn item_name(&self, language: &str, item: &str) -> &str {
        let name = self.items.get(item).map(|item| item.name.as_str());
        name.and_then(|name| self.text(language, name))
            .unwrap_or_default()
    }

    pub fn journal_title(&self, language: &str, group: &str) -> &str {
        let title = self.facts.journal.get(group).map(|it| it.title.as_str());
        title
            .and_then(|title| self.text(language, title))
            .unwrap_or_default()
    }

    /// Facts with their first values. The clock adds its own.
    pub fn fact(&self, name: &str) -> Option<Fact> {
        if TIMES.contains(&name) {
            return Some(Fact::Number(0.0));
        }
        self.facts.facts.get(name).cloned()
    }

    pub fn fact_names(&self) -> impl Iterator<Item = &str> {
        let facts = self.facts.facts.keys().map(String::as_str);
        facts.chain(TIMES)
    }

    /// The facts of the project with the quests that begin in this file: the
    /// project knows of them only after a save.
    pub fn facts_with(&self, topics: &Topics) -> FactsCatalog {
        let mut facts = self.facts.clone();
        for (id, _) in topics.quests().iter().filter(|(_, it)| it.title.is_some()) {
            let group = || JournalGroupDefinition {
                title: String::new(),
            };
            facts.journal.entry(id.clone()).or_insert_with(group);
        }
        facts
    }

    /// Properties of speakers with every value they can have: what people in
    /// the scenes are, and what authors have declared.
    pub fn speakers(&self, topics: &Topics) -> BTreeMap<String, Vec<Fact>> {
        let mut all: BTreeMap<String, Vec<Fact>> = BTreeMap::new();
        for (name, value) in self.people.values().flat_map(|person| &person.props) {
            let values = all.entry(name.clone()).or_default();
            if !values.contains(value) {
                values.push(value.clone());
            }
        }
        let declared = self.declared.values().chain([topics.speakers()]);
        for (name, texts) in declared.flatten() {
            let values = all.entry(name.clone()).or_default();
            for text in texts {
                let value = Fact::String(text.clone());
                if !values.contains(&value) {
                    values.push(value);
                }
            }
        }
        let text = |value: &Fact| match value {
            Fact::String(text) => text.clone(),
            _ => String::new(),
        };
        for values in all.values_mut() {
            // Most often this is a script that leaves it to the scene.
            if values.len() > 1 {
                values.retain(|value| *value != Fact::String(String::new()));
            }
            values.sort_by_key(text);
        }
        all
    }
}

fn fluent_files(folder: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut folders = vec![folder.to_owned()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
            let path = entry.path();
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                folders.push(path);
            } else if path.extension().is_some_and(|it| it == "ftl") {
                found.push(path);
            }
        }
    }
    found.sort();
    found
}

/// Properties of scripts with their first values, by the path of the script.
type Defaults = BTreeMap<String, BTreeMap<String, ScriptPropValue>>;

fn defaults(project: &Project, warn: &mut impl FnMut(String)) -> Defaults {
    const END: &str = ".props.ron";
    let mut all = Defaults::new();
    for path in files::assets(project, &[END]) {
        let read = fs::read_to_string(project.assets_root().join(&path));
        match read
            .map_err(|error| error.to_string())
            .and_then(|source| ron::from_str(&source).map_err(|error| error.to_string()))
        {
            Ok(props) => {
                let script = path.trim_end_matches(END);
                all.insert(format!("{script}.luau"), props);
            }
            Err(error) => warn(format!("{path}: {error}")),
        }
    }
    all
}

/// Entities of scenes and prefabs whose script has a name for them.
fn people(project: &Project, warn: &mut impl FnMut(String)) -> BTreeMap<String, Person> {
    let defaults = defaults(project, warn);
    let mut files = BTreeMap::new();
    for path in files::assets(project, &[".ron"]) {
        let is_scene = path.starts_with("scenes/") || path.ends_with(".prefab.ron");
        // Other files have endings of their own, like .item.ron.
        let name = path.rsplit('/').next().unwrap_or_default();
        if !is_scene || !path.ends_with(".prefab.ron") && name.matches('.').count() > 1 {
            continue;
        }
        let read = fs::read_to_string(project.assets_root().join(&path));
        match read
            .map_err(|error| error.to_string())
            .and_then(|source| ron::from_str::<SceneFile>(&source).map_err(|e| e.to_string()))
        {
            Ok(scene) => {
                files.insert(path, scene);
            }
            Err(error) => warn(format!("{path}: {error}")),
        }
    }
    let mut people: BTreeMap<String, Person> = BTreeMap::new();
    for (place, scene) in &files {
        for entity in &scene.entities {
            let Some((tag, props, dialogues)) = person(entity, &files, &defaults) else {
                continue;
            };
            let person = Person {
                props,
                place: place.clone(),
                dialogues,
                elsewhere: false,
            };
            match people.get(&tag) {
                None => {
                    people.insert(tag, person);
                }
                // Ten guards who are alike are one guard for an author.
                Some(same)
                    if (&same.props, &same.dialogues) == (&person.props, &person.dialogues) => {}
                Some(_) => {
                    people.insert(format!("{tag} ({place})"), person);
                }
            }
        }
    }
    people
}

fn person(
    entity: &SerializedEntity,
    files: &BTreeMap<String, SceneFile>,
    defaults: &Defaults,
) -> Option<(String, BTreeMap<String, Fact>, Vec<String>)> {
    let read = |name: &str| entity.components.get(name).cloned();
    let mut script = read("ScriptComponent");
    let mut tag = read("Tag");
    if let Some(instance) = read("PrefabInstance") {
        let instance: PrefabInstance = instance.into_rust().ok()?;
        let prefab = &files.get(&instance.path.to_string())?.entities;
        let root = prefab.iter().find(|entity| entity.parent.is_none())?;
        let changes = instance.overrides.get(&root.uuid);
        let changed = |name: &str| {
            let value = root.components.get(name).cloned();
            match changes.and_then(|changes| changes.get(name)) {
                Some(change) => change_value(value, change),
                None => value,
            }
        };
        script = changed("ScriptComponent");
        tag = changed("Tag");
    }
    let script: ScriptComponent = script?.into_rust().ok()?;
    // The game takes from a scene only what the script has declared.
    let mut dialogues = Vec::new();
    let props = defaults.get(&script.path)?.iter();
    let props: BTreeMap<String, Fact> = props
        .filter_map(|(name, default)| {
            let changed = script.props.get(name);
            let changed = changed.filter(|value| value.matches_default(default));
            let value = match changed.unwrap_or(default) {
                ScriptPropValue::Bool(value) => Fact::Bool(*value),
                ScriptPropValue::Number(value) => Fact::Number(*value),
                ScriptPropValue::String(value) => Fact::String(value.clone()),
                ScriptPropValue::Asset(path) => {
                    if DIALOGUES.iter().any(|end| path.ends_with(end)) {
                        dialogues.push(path.clone());
                    }
                    return None;
                }
                ScriptPropValue::Entity(_) => return None,
            };
            Some((name.clone(), value))
        })
        .collect();
    let name = match props.get(NAME) {
        Some(Fact::String(name)) if !name.is_empty() => name,
        _ => return None,
    };
    let tag = tag.and_then(|tag| tag.into_rust::<String>().ok());
    let tag = tag.unwrap_or_else(|| name.clone());
    Some((tag, props, dialogues))
}

fn change_value(value: Option<Value>, change: &PrefabOverride) -> Option<Value> {
    match change {
        PrefabOverride::Remove => None,
        PrefabOverride::Replace(value) => Some(value.clone()),
        PrefabOverride::Fields(fields) => {
            let mut value = value?;
            for (path, field) in fields {
                set_field(&mut value, path, field.as_ref());
            }
            Some(value)
        }
    }
}

fn set_field(value: &mut Value, path: &[String], field: Option<&Value>) {
    let (Value::Map(map), Some((first, rest))) = (value, path.split_first()) else {
        return;
    };
    let key = Value::String(first.clone());
    if !rest.is_empty() {
        if let Some(inner) = map.get_mut(&key) {
            set_field(inner, rest, field);
        }
    } else if let Some(field) = field {
        map.insert(key, field.clone());
    } else {
        map.remove(&key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn people_come_from_scenes_and_prefabs() -> Result<(), Box<dyn std::error::Error>> {
        let folder = tempfile::tempdir()?;
        let project = Project::create(folder.path(), "Port", None)?;
        let guard = |uuid: u8, name: &str, role: &str| {
            format!(
                r#"(uuid: "00000000-0000-0000-0000-0000000000{uuid:02}", parent: None, components: {{
                    "Tag": "{name}",
                    "ScriptComponent": {{"path": "scripts/a.luau", "props": {{
                        "name": {{"kind": "String", "value": "port-{name}"}},
                        "role": {{"kind": "String", "value": "{role}"}},
                        "talk": {{"kind": "Asset", "value": "topics/{role}.topics.ron"}},
                    }}}},
                }})"#
            )
        };
        let file =
            |entities: &[String]| format!("(version: 1, entities: [{}])", entities.join(","));
        let assets = project.assets_root();
        fs::create_dir_all(assets.join("prefabs"))?;
        let prefab = file(&[guard(1, "Guard", "guard")]);
        fs::write(assets.join("prefabs/guard.prefab.ron"), prefab)?;
        let instance = r#"(uuid: "00000000-0000-0000-0000-000000000009", parent: None, components: {
            "PrefabInstance": {
                "instance_uuid": "00000000-0000-0000-0000-000000000009",
                "path": "prefabs/guard.prefab.ron",
                "root_transform": {"position": [0.0, 0.0, 0.0], "rotation": [0.0, 0.0, 0.0, 1.0], "scale": [1.0, 1.0, 1.0]},
                "overrides": {"00000000-0000-0000-0000-000000000001": {
                    "ScriptComponent": {"kind": "Fields", "fields": {
                        ["props", "role"]: Some({"kind": "String", "value": "captain"}),
                    }},
                }},
            },
        })"#;
        let people = [
            guard(2, "Mira", "smith"),
            guard(3, "Guard", "guard"),
            guard(4, "Guard", "guard"),
            instance.to_owned(),
        ];
        fs::write(assets.join("scenes/port.ron"), file(&people))?;
        let main = "port-Mira = Mira\nport-Guard = A guard\n";
        fs::write(project.root().join("locales/en/people.ftl"), main)?;
        fs::create_dir_all(assets.join("scripts"))?;
        let props =
            r#"{"name": String(""), "role": String(""), "rank": Number(1.0), "talk": Asset("")}"#;
        fs::write(assets.join("scripts/a.props.ron"), props)?;
        let catalog = Catalog::read(&project);
        assert_eq!(catalog.warnings, Vec::<String>::new());
        let role = |person: &str| {
            let person = catalog.people.get(person)?;
            match person.props.get("role")? {
                Fact::String(role) => Some(role.as_str()),
                _ => None,
            }
        };
        assert_eq!(role("Mira"), Some("smith"));
        assert_eq!(role("Guard"), Some("guard"));
        assert_eq!(role("Guard (scenes/port.ron)"), Some("captain"));
        assert_eq!(catalog.people.len(), 3);
        assert_eq!(catalog.person_name("ru", "Guard"), "A guard");
        let speakers = catalog.speakers(&Topics::default());
        assert_eq!(speakers["role"].len(), 3);
        assert_eq!(speakers["rank"], [Fact::Number(1.0)]);
        // A file that somebody names is only for them. One that nobody names
        // yet is for everybody.
        let anybody = Answer::default();
        let open = |file: &str| -> Result<Vec<bool>, Box<dyn std::error::Error>> {
            let catalog = catalog.clone().without(&file.parse()?);
            let people = catalog.people.values();
            Ok(people.map(|it| it.could_say(None, &anybody)).collect())
        };
        assert_eq!(open("topics/smith.topics.ron")?, [false, false, true]);
        assert_eq!(open("topics/new.topics.ron")?, [true; 3]);
        let smith = catalog.without(&"topics/smith.topics.ron".parse()?);
        assert_eq!(smith.people["Mira"].dialogues, [""; 0]);
        assert_eq!(smith.people["Guard"].dialogues, ["topics/guard.topics.ron"]);
        Ok(())
    }
}
