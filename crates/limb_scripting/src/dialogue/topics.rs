//! Talks about topics, the second kind of dialogue next to graphs. A talk
//! waits for one request of the player at a time and carries it out on a frame
//! boundary, as a graph does.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::Arc,
    time::Instant,
};

use limb_assets::AssetPath;
use limb_gameplay::{DialogueActive, DialogueSave, Effect, Expr, Fact};
use limb_localization::{LocArgs, LocValue, Localization};
use limb_scene::{Scene, Uuid};
use limb_topics::{Answer, Host, Keys, Kind, Library, Line, Then, Topics, files};
use mlua::{Lua, Table};

use super::{
    Advance, Content, DialogueError, DialogueRuntime, POLL_INTERVAL, Request, Session,
    apply_effects, eval_context, fingerprint, parse_path, speaker_values,
};
use crate::{EntityHandle, ScriptContext, game::GameApi, source::read_source};

static NOTHING: BTreeSet<String> = BTreeSet::new();

pub(super) fn is_topics(path: &AssetPath) -> bool {
    path.to_string().ends_with(files::EXTENSION)
}

/// A file of topics that is ready for talks.
pub(super) struct TopicFile {
    pub(super) library: Library,
    keys: Keys,
    /// Of the file itself: its texts can change under a talk.
    pub(super) revision: u64,
}

impl TopicFile {
    fn read(
        path: &AssetPath,
        bytes: &[u8],
        localization: Option<&Localization>,
    ) -> Result<Self, DialogueError> {
        let invalid = |message| DialogueError::Topics {
            path: path.clone(),
            message,
        };
        let source = std::str::from_utf8(bytes).map_err(|error| invalid(error.to_string()))?;
        let mut topics = files::parse(source).map_err(invalid)?;
        let keys = Keys::new(path);
        let mut language = String::new();
        // Links are found by the names of topics in the language of the player.
        if let Some(localization) = localization {
            language = localization.current_language().to_string();
            let ids: Vec<_> = topics
                .of(Kind::Topic)
                .map(|(id, _)| id.to_owned())
                .collect();
            for id in ids {
                if let Some(name) = localization.message(&keys.name(&id), &LocArgs::new()) {
                    topics.edit_topic(&id, |topic| topic.name.set(&language, name));
                }
            }
        }
        Ok(Self {
            library: Library::new(topics, &language),
            keys,
            revision: fingerprint(bytes),
        })
    }

    /// The key of what is said. None when only a sound says it.
    fn text_key(
        &self,
        localization: Option<&Localization>,
        topic: &str,
        answer: &Answer,
        args: &LocArgs,
    ) -> Option<String> {
        let key = self.keys.answer(topic, &answer.id);
        let is_silent = answer.sound.is_some()
            && localization.is_some_and(|texts| texts.message(&key, args).is_none());
        (!is_silent).then_some(key)
    }
}

/// An answer with a broken expression is never said, or does less than it
/// says. The check of the project shows more.
fn warn_about_expressions(path: &AssetPath, topics: &Topics) {
    for (topic, answer) in topics.answers() {
        let conditions = answer.conditions.iter().map(|it| Expr::parse(it).err());
        let effects = answer.effects.iter().map(|it| Effect::parse(it).err());
        for error in conditions.chain(effects).flatten() {
            tracing::warn!(%path, topic, answer = %answer.id, %error, "Broken expression in a topic");
        }
    }
}

struct Loaded {
    file: Arc<TopicFile>,
    /// The bytes that were read last. Broken ones do not change `file`.
    source: u64,
    texts: u64,
    reload_at: Instant,
}

/// Files of topics that the running game has used, by their paths.
#[derive(Default)]
pub(super) struct TopicFiles(BTreeMap<String, Loaded>);

impl TopicFiles {
    pub(super) fn clear(&mut self) {
        self.0.clear();
    }

    /// The current content of a file. An edit that cannot be read leaves the
    /// one before it in the game.
    pub(super) fn get(
        &mut self,
        root: &Path,
        path: &AssetPath,
        localization: Option<&Localization>,
    ) -> Result<Arc<TopicFile>, DialogueError> {
        let address = path.to_string();
        let texts = localization.map_or(0, Localization::revision);
        let now = Instant::now();
        if let Some(loaded) = self.0.get(&address)
            && loaded.texts == texts
            && now < loaded.reload_at
        {
            return Ok(Arc::clone(&loaded.file));
        }
        let bytes = read_source(root, path).map_err(|source| {
            self.0.remove(&address);
            DialogueError::Read {
                path: path.clone(),
                source,
            }
        })?;
        let source = fingerprint(&bytes);
        let old = self.0.remove(&address);
        let is_new = old.as_ref().is_none_or(|old| old.source != source);
        let file = match old {
            Some(old) if !is_new && old.texts == texts => old.file,
            old => match (TopicFile::read(path, &bytes, localization), old) {
                (Ok(file), _) => {
                    if is_new {
                        warn_about_expressions(path, file.library.topics());
                    }
                    Arc::new(file)
                }
                (Err(error), None) => return Err(error),
                (Err(error), Some(old)) => {
                    if is_new {
                        tracing::warn!(%path, %error, "Keeping the last valid topics");
                    }
                    old.file
                }
            },
        };
        let loaded = Loaded {
            file: Arc::clone(&file),
            source,
            texts,
            reload_at: now + POLL_INTERVAL,
        };
        self.0.insert(address, loaded);
        Ok(file)
    }
}

/// What the topics of a file can ask about the game.
fn host<'a>(
    save: &'a DialogueSave,
    game: &'a GameApi,
    (speaker, path): (Uuid, &str),
    values: &'a BTreeMap<String, Fact>,
) -> Host<'a> {
    let memory = save.memories.get(&speaker);
    Host {
        state: eval_context(game, memory, path, values),
        closed: memory
            .and_then(|memory| memory.closed.get(path))
            .unwrap_or(&NOTHING),
        known: save.topics.get(path).unwrap_or(&NOTHING),
    }
}

/// Values as the player reads them: one that is the key of a text, like the
/// name of a speaker, stands for that text.
fn readable(localization: Option<&Localization>, args: &BTreeMap<String, Fact>) -> LocArgs {
    let read = |value: &Fact| match value {
        Fact::Bool(value) => LocValue::Text(value.to_string()),
        Fact::Number(value) => LocValue::Number(*value),
        Fact::String(value) => LocValue::Text(
            localization
                .and_then(|texts| texts.message(value, &LocArgs::new()))
                .unwrap_or_else(|| value.clone()),
        ),
    };
    args.iter()
        .map(|(name, value)| (name.clone(), read(value)))
        .collect()
}

/// A line that a script has asked for by name.
pub(super) struct Called {
    file: Arc<TopicFile>,
    path: String,
    speaker: Uuid,
    line: Line,
    args: BTreeMap<String, Fact>,
}

impl DialogueRuntime {
    /// Whether the speaker of a new talk has a greeting for the player.
    pub(super) fn has_greeting(&self, session: &Session, game: &GameApi, scene: &Scene) -> bool {
        let Content::Topics(file) = &session.content else {
            return true;
        };
        let values = session.values(scene);
        let about = (session.speaker, session.address.as_str());
        let greeting = file.library.greet(&host(&self.save, game, about, &values));
        greeting.is_some()
    }

    pub(super) fn greet(
        &mut self,
        file: &Arc<TopicFile>,
        game: &mut GameApi,
        scene: &Scene,
        localization: Option<&Localization>,
    ) {
        let Some(session) = &self.session else {
            return;
        };
        let values = session.values(scene);
        let about = (session.speaker, session.address.as_str());
        let greeting = file.library.greet(&host(&self.save, game, about, &values));
        match greeting {
            Some((_, line)) => self.say(file, line, &values, game, localization),
            // The world has changed since the request.
            None => self.end(),
        }
    }

    /// Carry out what the player wants in a talk about topics. A graph that
    /// takes over starts its own way.
    pub(super) fn talk(
        &mut self,
        file: &Arc<TopicFile>,
        request: &Request,
        game: &mut GameApi,
        scene: &Scene,
        localization: Option<&Localization>,
    ) -> Option<Advance> {
        let (session, active) = (self.session.as_ref()?, self.save.active.as_ref()?);
        let mut talk = file.library.resume(&active.node, active.replied)?;
        let values = session.values(scene);
        let about = (session.speaker, session.address.as_str());
        let now = host(&self.save, game, about, &values);
        let line = match request {
            Request::Ask(topic, _) => talk.ask(&file.library, &now, topic),
            Request::Choose(id, _) if talk.choices().iter().any(|it| it.id == *id) => {
                let line = talk.choose(&file.library, &now, id);
                if line.is_none() {
                    self.save.active.as_mut()?.replied = true;
                    return None;
                }
                line
            }
            Request::Continue(_) => match talk.end() {
                Some(Then::Dialogue(path)) => return self.hand_over(path, game, scene),
                Some(_) => {
                    self.end();
                    return None;
                }
                None => None,
            },
            _ => None,
        };
        match line {
            Some(line) => self.say(file, line, &values, game, localization),
            None => tracing::warn!("Ignoring an unavailable or stale dialogue request"),
        }
        None
    }

    fn hand_over(&mut self, path: &str, game: &GameApi, scene: &Scene) -> Option<Advance> {
        let speaker = self.session.as_ref()?.speaker;
        self.end();
        let opened = parse_path(path).and_then(|path| {
            Session::open(
                path,
                speaker,
                &self.assets,
                self.rules.is_some(),
                scene,
                &game.catalog,
                &game.items,
            )
        });
        match opened {
            Ok(session) => {
                let start = session.start()?;
                self.session = Some(Box::new(session));
                Some(Advance::new(start))
            }
            Err(error) => {
                tracing::warn!(%path, %error, "Topics lead to a dialogue that cannot begin");
                None
            }
        }
    }

    /// An answer is said in a talk: it has its effects, and the player learns
    /// the topics that its text names.
    fn say(
        &mut self,
        file: &TopicFile,
        line: Line,
        values: &BTreeMap<String, Fact>,
        game: &mut GameApi,
        localization: Option<&Localization>,
    ) {
        let Some(session) = &self.session else {
            return;
        };
        let (speaker, path) = (session.speaker, session.address.clone());
        let args = self.carry_out(file, (speaker, &path), &line, values, game);
        let key = file.keys.answer(&line.topic, &line.answer.id);
        let text = localization
            .and_then(|texts| texts.message(&key, &readable(localization, &args)))
            .unwrap_or_default();
        let links = file
            .library
            .links(&host(&self.save, game, (speaker, &path), values), &text);
        self.learn(&path, links.into_iter().map(|link| link.topic));
        self.save.active = Some(DialogueActive {
            path,
            speaker,
            node: line.answer.id,
            check: None,
            args,
            replied: false,
            trail: Vec::new(),
        });
    }

    /// Returns the values of the text. They are about how things were before
    /// the effects.
    fn carry_out(
        &mut self,
        file: &TopicFile,
        (speaker, path): (Uuid, &str),
        line: &Line,
        values: &BTreeMap<String, Fact>,
        game: &mut GameApi,
    ) -> BTreeMap<String, Fact> {
        let before = host(&self.save, game, (speaker, path), values);
        let args = file.library.args(&before.state);
        self.learn(path, line.answer.opens.iter().cloned());
        let memory = self.save.memories.entry(speaker).or_default();
        let visits = memory.visits.entry(path.to_owned()).or_default();
        let visits = visits.entry(line.answer.id.clone()).or_default();
        *visits = visits.saturating_add(1);
        apply_effects(
            &line.effects,
            game,
            memory,
            values,
            &mut self.events,
            (speaker, path, &line.answer.id),
        );
        args
    }

    fn learn(&mut self, path: &str, topics: impl Iterator<Item = String>) {
        let mut topics = topics.peekable();
        if topics.peek().is_some() {
            let known = self.save.topics.entry(path.to_owned()).or_default();
            known.extend(topics);
        }
    }

    /// A line outside of any talk. It has its effects at once.
    pub(super) fn call(
        &mut self,
        path: &str,
        speaker: Uuid,
        name: &str,
        game: &mut GameApi,
        scene: &Scene,
        localization: Option<&Localization>,
    ) -> Result<Option<Called>, DialogueError> {
        let path = parse_path(path)?;
        if !is_topics(&path) {
            return Err(DialogueError::Path);
        }
        let file = self.files.get(&self.assets, &path, localization)?;
        let list = file.library.topics().topic(name);
        if list.is_none_or(|list| list.kind != Kind::Call) {
            return Err(DialogueError::MissingCall {
                path,
                name: name.to_owned(),
            });
        }
        let defaults = super::speaker_defaults(speaker, &self.assets, scene)?;
        let values = speaker_values(&defaults, speaker, scene);
        let path = path.to_string();
        let now = host(&self.save, game, (speaker, &path), &values);
        let Some(line) = file.library.call(&now, name) else {
            return Ok(None);
        };
        let args = self.carry_out(&file, (speaker, &path), &line, &values, game);
        Ok(Some(Called {
            file,
            path,
            speaker,
            line,
            args,
        }))
    }
}

impl Called {
    pub(super) fn present(
        &self,
        lua: &Lua,
        localization: Option<&Localization>,
    ) -> mlua::Result<Table> {
        let args = readable(localization, &self.args);
        let table = lua.create_table()?;
        table.raw_set("path", self.path.as_str())?;
        table.raw_set("speaker", lua.create_userdata(EntityHandle(self.speaker))?)?;
        let line = (self.line.topic.as_str(), &self.line.answer);
        present_line(lua, &table, &self.file, line, &args, localization)?;
        Ok(table)
    }
}

/// What both a talk and a call tell about a line.
fn present_line(
    lua: &Lua,
    table: &Table,
    file: &TopicFile,
    (topic, answer): (&str, &Answer),
    args: &LocArgs,
    localization: Option<&Localization>,
) -> mlua::Result<()> {
    table.raw_set("topic", topic)?;
    table.raw_set("node", answer.id.as_str())?;
    table.raw_set("text", file.text_key(localization, topic, answer, args))?;
    table.raw_set("args", arguments(lua, args)?)?;
    table.raw_set("sound", answer.sound.as_deref())
}

pub(super) fn present(
    lua: &Lua,
    context: &ScriptContext,
    session: &Session,
    file: &TopicFile,
    active: &DialogueActive,
) -> mlua::Result<Option<Table>> {
    let library = &file.library;
    let (Some(talk), Some((topic, answer))) = (
        library.resume(&active.node, active.replied),
        library.find(&active.node),
    ) else {
        return Ok(None);
    };
    let localization = context.presentation.localization.as_ref();
    let values = session.values(&context.scene);
    let about = (active.speaker, active.path.as_str());
    let now = host(&context.dialogue.save, &context.game, about, &values);

    let table = lua.create_table()?;
    table.raw_set("path", active.path.as_str())?;
    table.raw_set(
        "speaker",
        lua.create_userdata(EntityHandle(active.speaker))?,
    )?;
    let args = readable(localization, &active.args);
    present_line(lua, &table, file, (topic, answer), &args, localization)?;

    let rows = lua.create_table()?;
    let current = readable(localization, &library.args(&now.state));
    for choice in talk.choices() {
        let row = lua.create_table()?;
        row.raw_set("id", choice.id.as_str())?;
        row.raw_set("text", file.keys.choice(topic, &answer.id, &choice.id))?;
        row.raw_set("args", arguments(lua, &current)?)?;
        rows.raw_push(row)?;
    }
    table.raw_set("choices", rows)?;
    table.raw_set("can_continue", talk.end().is_some())?;
    table.raw_set("next_is_menu", false)?;
    table.raw_set("depth", 0)?;

    // Whatever is here can be asked about now.
    let (links, topics) = (lua.create_table()?, lua.create_table()?);
    if talk.end().is_none() && talk.choices().is_empty() {
        let key = file.keys.answer(topic, &answer.id);
        let text = localization.and_then(|texts| texts.message(&key, &args));
        for link in library.links(&now, text.as_deref().unwrap_or_default()) {
            let row = lua.create_table()?;
            row.raw_set("id", link.topic)?;
            row.raw_set("first", link.range.start + 1)?;
            row.raw_set("last", link.range.end)?;
            links.raw_push(row)?;
        }
        let mut names: Vec<_> = talk
            .topics(library, &now)
            .into_iter()
            .map(|id| {
                let key = file.keys.name(&id);
                let name = localization.and_then(|texts| texts.message(&key, &LocArgs::new()));
                (name.unwrap_or_default().to_lowercase(), key, id)
            })
            .collect();
        names.sort_unstable();
        for (_, key, id) in names {
            let row = lua.create_table()?;
            row.raw_set("id", id)?;
            row.raw_set("text", key)?;
            topics.raw_push(row)?;
        }
    }
    table.raw_set("links", links)?;
    table.raw_set("topics", topics)?;
    Ok(Some(table))
}

fn arguments(lua: &Lua, args: &LocArgs) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    for (name, value) in args {
        match value {
            LocValue::Text(text) => table.raw_set(name.as_str(), text.as_str())?,
            LocValue::Number(number) => table.raw_set(name.as_str(), *number)?,
        }
    }
    Ok(table)
}
