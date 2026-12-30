mod topics;

use std::{
    collections::{BTreeMap, BTreeSet, btree_map::Entry},
    hash::{DefaultHasher, Hash, Hasher},
    io,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use limb_assets::{AssetError, AssetPath};
use limb_gameplay::{
    CompiledChoice, CompiledContinuation, CompiledDialogue, CompiledNode, DIALOGUE_END as END,
    DialogueActive, DialogueCheck, DialogueGraph, DialogueMemory, DialogueSave, DialogueStep,
    Effect, EffectAction, EvalContext, Expr, Fact, FactType, FactsCatalog, ItemCatalog,
};
use limb_localization::Localization;
use limb_scene::{ItemStack, Scene, ScriptComponent, ScriptPropValue, Uuid};
use mlua::{AnyUserData, Lua, Table, Value};

use crate::{
    EntityHandle, ScriptingError,
    api::{read_context, with_context},
    game::GameApi,
    read_script_props,
    source::read_source,
};
use topics::{TopicFile, TopicFiles, is_topics};

const MAX_STEPS: u8 = 64;
const POLL_INTERVAL: Duration = Duration::from_millis(250);
static NO_VALUES: BTreeMap<String, Fact> = BTreeMap::new();
static NO_VISITS: BTreeMap<String, u64> = BTreeMap::new();

#[derive(Debug, thiserror::Error)]
enum DialogueError {
    #[error(transparent)]
    AssetPath(#[from] AssetError),
    #[error("dialogue path must name an asset-relative .dialogue.ron or .topics.ron file")]
    Path,
    #[error("cannot read dialogue {path}")]
    Read {
        path: AssetPath,
        #[source]
        source: io::Error,
    },
    #[error("cannot parse dialogue {path}")]
    Parse {
        path: AssetPath,
        #[source]
        source: Box<ron::error::SpannedError>,
    },
    #[error("dialogue {path} is invalid for speaker {speaker}: {problems}")]
    Graph {
        path: AssetPath,
        speaker: Uuid,
        problems: String,
    },
    #[error("dialogue speaker {0} no longer exists")]
    SpeakerGone(Uuid),
    #[error("cannot read speaker {speaker} properties")]
    SpeakerProps {
        speaker: Uuid,
        #[source]
        source: Box<ScriptingError>,
    },
    #[error("node {node:?} no longer exists as a Say node in {path}")]
    MissingNode { path: AssetPath, node: String },
    #[error("cannot read topics {path}: {message}")]
    Topics { path: AssetPath, message: String },
    #[error("answer {answer:?} no longer exists in {path}")]
    MissingAnswer { path: AssetPath, answer: String },
    #[error("{path} has no call {name:?}")]
    MissingCall { path: AssetPath, name: String },
}

fn parse_path(raw: &str) -> Result<AssetPath, DialogueError> {
    let path: AssetPath = raw.parse()?;
    let canonical = path.to_string();
    if path.is_builtin()
        || canonical.contains('#')
        || !(canonical.ends_with(".dialogue.ron") || is_topics(&path))
    {
        return Err(DialogueError::Path);
    }
    Ok(path)
}

enum Content {
    Graph(CompiledDialogue),
    Topics(Arc<TopicFile>),
}

struct Session {
    path: AssetPath,
    address: String,
    speaker: Uuid,
    content: Content,
    speaker_defaults: BTreeMap<String, Fact>,
    source: u64,
    // Failed edits are remembered in source but don't change the active revision.
    live_revision: u64,
    reload_at: Instant,
}

impl Session {
    fn open(
        path: AssetPath,
        speaker: Uuid,
        root: &Path,
        rules: bool,
        scene: &Scene,
        catalog: &FactsCatalog,
        items: &ItemCatalog,
    ) -> Result<Self, DialogueError> {
        let bytes = read_source(root, &path).map_err(|source| DialogueError::Read {
            path: path.clone(),
            source,
        })?;
        let source = fingerprint(&bytes);
        let graph = parse_graph(&path, &bytes)?;
        let (graph, speaker_defaults) =
            compile(graph, &path, speaker, root, rules, scene, (catalog, items))?;
        Ok(Self {
            address: path.to_string(),
            path,
            speaker,
            content: Content::Graph(graph),
            speaker_defaults,
            source,
            live_revision: source,
            reload_at: Instant::now() + POLL_INTERVAL,
        })
    }

    fn values(&self, scene: &Scene) -> BTreeMap<String, Fact> {
        speaker_values(&self.speaker_defaults, self.speaker, scene)
    }

    /// The first node of a graph.
    fn start(&self) -> Option<String> {
        match &self.content {
            Content::Graph(graph) => Some(graph.start.clone()),
            Content::Topics(_) => None,
        }
    }

    fn node(&self, id: &str) -> Option<&CompiledNode> {
        match &self.content {
            Content::Graph(graph) => graph.nodes.get(id),
            Content::Topics(_) => None,
        }
    }
}

/// What the scene says about a speaker in place of the defaults of its script.
fn speaker_values(
    defaults: &BTreeMap<String, Fact>,
    speaker: Uuid,
    scene: &Scene,
) -> BTreeMap<String, Fact> {
    let mut values = defaults.clone();
    let Some(script) = scene
        .entity_by_uuid(speaker)
        .and_then(|entity| scene.component::<ScriptComponent>(entity))
    else {
        return values;
    };
    for (name, value) in &mut values {
        if let Some(overridden) = script
            .props
            .get(name)
            .filter(|value| value.is_valid())
            .and_then(prop_fact)
            .filter(|overridden| FactType::of(overridden) == FactType::of(value))
        {
            *value = overridden;
        }
    }
    values
}

fn fingerprint(bytes: &[u8]) -> u64 {
    let mut hasher = DefaultHasher::new();
    bytes.hash(&mut hasher);
    hasher.finish()
}

fn parse_graph(path: &AssetPath, bytes: &[u8]) -> Result<DialogueGraph, DialogueError> {
    ron::de::from_bytes(bytes).map_err(|source| DialogueError::Parse {
        path: path.clone(),
        source: Box::new(source),
    })
}

fn compile(
    graph: DialogueGraph,
    path: &AssetPath,
    speaker: Uuid,
    root: &Path,
    rules: bool,
    scene: &Scene,
    (catalog, items): (&FactsCatalog, &ItemCatalog),
) -> Result<(CompiledDialogue, BTreeMap<String, Fact>), DialogueError> {
    let mut defaults = speaker_defaults(speaker, root, scene)?;
    let schema = defaults
        .iter()
        .map(|(name, value)| (name.clone(), FactType::of(value)))
        .collect();
    let graph = graph
        .compile_with_items(catalog, Some(&schema), rules, items)
        .map_err(|problems| DialogueError::Graph {
            path: path.clone(),
            speaker,
            problems: problems
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("; "),
        })?;
    defaults.retain(|name, _| graph.speaker_requirements.contains_key(name));
    Ok((graph, defaults))
}

fn speaker_defaults(
    speaker: Uuid,
    root: &Path,
    scene: &Scene,
) -> Result<BTreeMap<String, Fact>, DialogueError> {
    let entity = scene
        .entity_by_uuid(speaker)
        .ok_or(DialogueError::SpeakerGone(speaker))?;
    let Some(script) = scene.component::<ScriptComponent>(entity) else {
        return Ok(BTreeMap::new());
    };
    let props =
        read_script_props(root, &script.path).map_err(|source| DialogueError::SpeakerProps {
            speaker,
            source: Box::new(source),
        })?;
    Ok(props
        .into_iter()
        .filter_map(|(name, value)| prop_fact(&value).map(|value| (name, value)))
        .collect())
}

fn prop_fact(value: &ScriptPropValue) -> Option<Fact> {
    Some(match value {
        ScriptPropValue::Bool(value) => Fact::Bool(*value),
        ScriptPropValue::Number(value) => Fact::Number(*value),
        ScriptPropValue::String(value) => Fact::String(value.clone()),
        ScriptPropValue::Entity(_) | ScriptPropValue::Asset(_) => return None,
    })
}

enum Request {
    Start(Box<Session>),
    Choose(String, Option<u64>),
    /// A topic, by its ID.
    Ask(String, Option<u64>),
    /// So many menus back.
    Back(usize, Option<u64>),
    Continue(Option<u64>),
    Finish,
}

impl Request {
    /// What the talk looked like when it was asked for.
    fn revision(&self) -> Option<u64> {
        match self {
            Self::Choose(_, revision)
            | Self::Ask(_, revision)
            | Self::Back(_, revision)
            | Self::Continue(revision) => *revision,
            Self::Start(_) | Self::Finish => None,
        }
    }
}

pub(crate) struct Advance {
    target: String,
    steps: u8,
    check: Option<DialogueCheck>,
    trail: Vec<DialogueStep>,
}

impl Advance {
    fn new(target: String) -> Self {
        Self::after(target, Vec::new())
    }

    fn after(target: String, trail: Vec<DialogueStep>) -> Self {
        Self {
            target,
            steps: 0,
            check: None,
            trail,
        }
    }

    pub(crate) fn checked(&mut self, pending: PendingCheck, success: bool) {
        self.check = Some(DialogueCheck {
            name: pending.name,
            difficulty: pending.difficulty,
            success,
        });
        self.target = if success {
            pending.success
        } else {
            pending.failure
        };
    }
}

pub(crate) struct PendingCheck {
    pub(crate) speaker: Uuid,
    pub(crate) name: String,
    pub(crate) difficulty: f64,
    success: String,
    failure: String,
}

pub(crate) struct DialogueEvent {
    pub(crate) speaker: Uuid,
    pub(crate) path: String,
    pub(crate) node: String,
    pub(crate) name: String,
}

#[derive(Default)]
pub struct DialogueRuntime {
    assets: PathBuf,
    pub(crate) rules: Option<AssetPath>,
    save: DialogueSave,
    session: Option<Box<Session>>,
    files: TopicFiles,
    request: Option<Request>,
    accepted: bool,
    pub(crate) events: Vec<DialogueEvent>,
    pub(crate) rule_errors: BTreeSet<(AssetPath, String)>,
}

impl DialogueRuntime {
    pub fn configure(&mut self, assets: &Path, rules: Option<&AssetPath>) {
        self.assets = assets.to_owned();
        self.rules = rules.cloned();
    }

    pub fn set_assets(&mut self, assets: &Path) {
        if self.assets != assets {
            self.assets = assets.to_owned();
            self.files.clear();
        }
    }

    pub fn begin_frame(&mut self) {
        self.accepted = false;
    }

    pub fn needs_boundary(&self) -> bool {
        self.request.is_some() || self.session.is_some() || !self.events.is_empty()
    }

    pub fn active(&self) -> Option<&DialogueActive> {
        self.save.active.as_ref()
    }

    pub fn memories(&self) -> &BTreeMap<Uuid, DialogueMemory> {
        &self.save.memories
    }

    /// Topics the player has heard of, by the path of their file.
    pub fn known_topics(&self) -> &BTreeMap<String, BTreeSet<String>> {
        &self.save.topics
    }

    pub fn snapshot(&self) -> DialogueSave {
        self.save.clone()
    }

    pub fn leave_scene(&mut self) {
        self.end();
        self.request = None;
        self.events.clear();
    }

    pub fn new_game(&mut self) {
        self.leave_scene();
        self.save.memories.clear();
        self.save.topics.clear();
    }

    fn open(
        &mut self,
        path: AssetPath,
        speaker: Uuid,
        scene: &Scene,
        (catalog, items): (&FactsCatalog, &ItemCatalog),
        localization: Option<&Localization>,
    ) -> Result<Session, DialogueError> {
        if !is_topics(&path) {
            let rules = self.rules.is_some();
            return Session::open(path, speaker, &self.assets, rules, scene, catalog, items);
        }
        let file = self.files.get(&self.assets, &path, localization)?;
        Ok(Session {
            address: path.to_string(),
            speaker_defaults: speaker_defaults(speaker, &self.assets, scene)?,
            path,
            speaker,
            source: file.revision,
            live_revision: file.revision,
            content: Content::Topics(file),
            reload_at: Instant::now(),
        })
    }

    /// Restore the node exactly, without incrementing visits or replaying effects.
    /// An authored change since saving can invalidate the saved node; that does
    /// not invalidate the rest of the loaded game.
    pub fn restore(
        &mut self,
        snapshot: DialogueSave,
        catalog: &FactsCatalog,
        scene: &Scene,
        items: &ItemCatalog,
        localization: Option<&Localization>,
    ) {
        self.leave_scene();
        self.save = snapshot;
        let Some(active) = self.save.active.clone() else {
            return;
        };
        let open = || {
            let path = parse_path(&active.path)?;
            let session = self.open(path, active.speaker, scene, (catalog, items), localization)?;
            if let Content::Topics(file) = &session.content {
                if file.library.find(&active.node).is_none() {
                    return Err(DialogueError::MissingAnswer {
                        path: session.path,
                        answer: active.node,
                    });
                }
            } else if !matches!(session.node(&active.node), Some(CompiledNode::Say { .. })) {
                return Err(DialogueError::MissingNode {
                    path: session.path,
                    node: active.node,
                });
            }
            Ok(session)
        };
        match open() {
            Ok(session) => self.session = Some(Box::new(session)),
            Err(error) => {
                tracing::warn!(%error, "Cannot restore the saved dialogue; ending conversation");
                self.end();
            }
        }
    }

    fn enqueue(&mut self, request: Request) {
        if self.accepted {
            tracing::warn!("Ignoring a second dialogue request in one frame");
        } else {
            self.accepted = true;
            self.request = Some(request);
        }
    }

    /// Returns false when somebody talks already, or has nothing to say.
    fn start(
        &mut self,
        raw: &str,
        speaker: Uuid,
        game: &GameApi,
        scene: &Scene,
        localization: Option<&Localization>,
    ) -> Result<bool, DialogueError> {
        if self.accepted {
            tracing::warn!("Ignoring a second dialogue request in one frame");
            return Ok(false);
        }
        if self.session.is_some() {
            return Ok(false);
        }
        let path = parse_path(raw)?;
        let content = (&game.catalog, &game.items);
        let session = self.open(path, speaker, scene, content, localization)?;
        if !self.has_greeting(&session, game, scene) {
            return Ok(false);
        }
        self.enqueue(Request::Start(Box::new(session)));
        Ok(true)
    }

    fn end(&mut self) {
        self.save.active = None;
        self.session = None;
    }

    fn refresh_topics(&mut self, localization: Option<&Localization>) {
        let (Some(session), Some(active)) = (self.session.as_mut(), self.save.active.as_ref())
        else {
            return;
        };
        match self.files.get(&self.assets, &session.path, localization) {
            Ok(file) if file.library.find(&active.node).is_some() => {
                session.live_revision = file.revision;
                session.content = Content::Topics(file);
            }
            Ok(_) => {
                tracing::warn!(path = %session.path, answer = %active.node, "Current answer disappeared; ending conversation");
                self.end();
            }
            Err(error) => {
                tracing::warn!(path = %session.path, %error, "Topics unavailable during reload; ending conversation");
                self.end();
            }
        }
    }

    fn refresh(
        &mut self,
        scene: &Scene,
        catalog: &FactsCatalog,
        items: &ItemCatalog,
        localization: Option<&Localization>,
    ) {
        let Some(session) = self.session.as_mut() else {
            return;
        };
        if scene.entity_by_uuid(session.speaker).is_none() {
            self.end();
            return;
        }
        if matches!(session.content, Content::Topics(_)) {
            return self.refresh_topics(localization);
        }
        if Instant::now() < session.reload_at {
            return;
        }
        session.reload_at = Instant::now() + POLL_INTERVAL;
        let bytes = match read_source(&self.assets, &session.path) {
            Ok(bytes) => bytes,
            Err(error) => {
                tracing::warn!(path = %session.path, %error, "Dialogue unavailable during reload; ending conversation");
                self.end();
                return;
            }
        };
        let revision = fingerprint(&bytes);
        if revision == session.source {
            return;
        }
        // A bad intermediate edit should warn only once for those bytes.
        session.source = revision;
        let graph = match parse_graph(&session.path, &bytes) {
            Ok(graph) => graph,
            Err(error) => {
                tracing::warn!(path = %session.path, %error, detail = ?error, "Keeping the last valid dialogue graph");
                return;
            }
        };
        if let Some(active) = self.save.active.as_ref()
            && !matches!(
                graph.nodes.get(&active.node),
                Some(limb_gameplay::DialogueNode::Say { .. })
            )
        {
            tracing::warn!(path = %session.path, node = %active.node, "Current dialogue node disappeared; ending conversation");
            self.end();
            return;
        }
        match compile(
            graph,
            &session.path,
            session.speaker,
            &self.assets,
            self.rules.is_some(),
            scene,
            (catalog, items),
        ) {
            Ok((graph, defaults)) => {
                session.content = Content::Graph(graph);
                session.speaker_defaults = defaults;
                session.live_revision = revision;
            }
            Err(error) => {
                tracing::warn!(path = %session.path, %error, "Keeping the last valid dialogue graph")
            }
        }
    }

    pub(crate) fn prepare(
        &mut self,
        game: &mut GameApi,
        scene: &Scene,
        localization: Option<&Localization>,
    ) -> Option<Advance> {
        self.refresh(scene, &game.catalog, &game.items, localization);
        let request = self.request.take()?;
        let missing_choice = || tracing::warn!("Ignoring an unavailable or stale dialogue request");
        if let Some(session) = &self.session
            && let Content::Topics(file) = &session.content
            && !matches!(request, Request::Start(_) | Request::Finish)
        {
            if request.revision() != self.live_revision() {
                missing_choice();
                return None;
            }
            let file = Arc::clone(file);
            return self.talk(&file, &request, game, scene, localization);
        }
        match request {
            Request::Start(session) => {
                scene.entity_by_uuid(session.speaker)?;
                let topics = match &session.content {
                    Content::Topics(file) => Some(Arc::clone(file)),
                    Content::Graph(_) => None,
                };
                let start = session.start();
                self.session = Some(session);
                if let Some(file) = topics {
                    self.greet(&file, game, scene, localization);
                }
                start.map(Advance::new)
            }
            Request::Ask(..) => {
                missing_choice();
                None
            }
            Request::Finish => {
                self.end();
                None
            }
            Request::Continue(revision) => match self
                .live_revision()
                .filter(|&current| Some(current) == revision)
                .and_then(|_| self.continuation())
            {
                Some(CompiledContinuation::Next(to)) => {
                    let trail = self.active().map(|active| active.trail.clone());
                    Some(Advance::after(to.clone(), trail.unwrap_or_default()))
                }
                Some(CompiledContinuation::End) => Some(Advance::new(END.to_owned())),
                _ => {
                    missing_choice();
                    None
                }
            },
            Request::Back(steps, revision) => {
                if revision != self.live_revision() || !self.go_back(steps) {
                    missing_choice();
                }
                None
            }
            Request::Choose(id, revision) => {
                let missing_choice = || tracing::warn!(choice = %id, "Ignoring an unavailable or stale dialogue request");
                let (Some(session), Some(active)) =
                    (self.session.as_ref(), self.save.active.as_ref())
                else {
                    missing_choice();
                    return None;
                };
                if Some(session.live_revision) != revision {
                    missing_choice();
                    return None;
                }
                let Some(CompiledNode::Say {
                    next: CompiledContinuation::Choices(choices),
                    ..
                }) = session.node(&active.node)
                else {
                    missing_choice();
                    return None;
                };
                let values = session.values(scene);
                let Some(choice) = choices
                    .iter()
                    .find(|choice| choice.id == id && self.visible(session, choice, game, &values))
                else {
                    missing_choice();
                    return None;
                };
                let target = choice.target.clone();
                let active = active.clone();
                let memory = self.save.memories.entry(active.speaker).or_default();
                // Apply the effects only after validating the stable ID.
                // Do not re-check eligibility after its own effects.
                apply_effects(
                    &choice.effects,
                    game,
                    memory,
                    &values,
                    &mut self.events,
                    (active.speaker, &active.path, &active.node),
                );
                let mut trail = active.trail;
                trail.push(DialogueStep {
                    node: active.node,
                    choice: id,
                });
                Some(Advance::after(target, trail))
            }
        }
    }

    fn live_revision(&self) -> Option<u64> {
        self.session.as_ref().map(|session| session.live_revision)
    }

    /// Menus on the way here that are still there, with their places in the
    /// trail.
    fn menus(&self) -> impl DoubleEndedIterator<Item = (usize, &DialogueStep, &[CompiledChoice])> {
        let talk = self.session.as_ref().zip(self.save.active.as_ref());
        let steps = talk.into_iter().flat_map(|(session, active)| {
            let steps = active.trail.iter().enumerate();
            steps.map(move |(at, step)| (session, at, step))
        });
        steps.filter_map(|(session, at, step)| match session.node(&step.node)? {
            CompiledNode::Say {
                next: CompiledContinuation::Choices(choices),
                ..
            } if !self.closed(session.speaker, &session.address, &step.node) => {
                Some((at, step, choices.as_slice()))
            }
            _ => None,
        })
    }

    /// Return to a menu as it is now. Nothing is said, so nothing has effects.
    fn go_back(&mut self, steps: usize) -> bool {
        let first = self.menus().next().map(|(at, ..)| at);
        let menu = self.menus().rev().nth(steps.saturating_sub(1));
        let Some(at) = menu.map(|(at, ..)| at).or(first) else {
            return false;
        };
        let Some(active) = self.save.active.as_mut() else {
            return false;
        };
        active.node.clone_from(&active.trail[at].node);
        active.trail.truncate(at);
        active.check = None;
        true
    }

    fn continuation(&self) -> Option<&CompiledContinuation> {
        let (session, active) = (self.session.as_ref()?, self.save.active.as_ref()?);
        match session.node(&active.node)? {
            CompiledNode::Say { next, .. } => Some(next),
            _ => None,
        }
    }

    fn closed(&self, speaker: Uuid, path: &str, node: &str) -> bool {
        self.save
            .memories
            .get(&speaker)
            .and_then(|memory| memory.closed.get(path))
            .is_some_and(|nodes| nodes.contains(node))
    }

    fn visible(
        &self,
        session: &Session,
        choice: &CompiledChoice,
        game: &GameApi,
        values: &BTreeMap<String, Fact>,
    ) -> bool {
        let path = session.address.as_str();
        !self.closed(session.speaker, path, &choice.target)
            && choice.condition.as_ref().is_none_or(|expr| {
                matches!(
                    expr.eval(&eval_context(
                        game,
                        self.save.memories.get(&session.speaker),
                        path,
                        values
                    )),
                    Ok(Fact::Bool(true))
                )
            })
    }

    pub(crate) fn advance(
        &mut self,
        game: &mut GameApi,
        scene: &Scene,
        travel: &mut Advance,
    ) -> Option<PendingCheck> {
        let session = self.session.as_ref()?;
        let speaker = session.speaker;
        let path = session.path.to_string();
        let values = session.values(scene);
        while travel.steps < MAX_STEPS {
            travel.steps += 1;
            let target = travel.target.as_str();
            if target == END || self.closed(speaker, &path, target) {
                self.end();
                return None;
            }
            let Some(node) = session.node(target) else {
                // A successfully compiled graph cannot reference missing nodes.
                tracing::error!(%path, %speaker, %target, "Dialogue references a missing node");
                self.end();
                return None;
            };
            let memory = self.save.memories.entry(speaker).or_default();
            let visits = memory
                .visits
                .entry(path.clone())
                .or_default()
                .entry(target.to_owned())
                .or_default();
            *visits = visits.saturating_add(1);
            match node {
                CompiledNode::Say { effects, .. } => {
                    apply_effects(
                        effects,
                        game,
                        memory,
                        &values,
                        &mut self.events,
                        (speaker, &path, target),
                    );
                    let mut trail = std::mem::take(&mut travel.trail);
                    // Whoever comes to a menu again is back at it.
                    if let Some(at) = trail.iter().position(|step| step.node == target) {
                        trail.truncate(at);
                    }
                    self.save.active = Some(DialogueActive {
                        path,
                        speaker,
                        node: target.to_owned(),
                        check: travel.check.take(),
                        args: BTreeMap::new(),
                        replied: false,
                        trail,
                    });
                    return None;
                }
                CompiledNode::Branch { cases, otherwise } => {
                    let context = eval_context(game, Some(memory), &path, &values);
                    travel.target = cases
                        .iter()
                        .find(|case| matches!(case.condition.eval(&context), Ok(Fact::Bool(true))))
                        .map_or_else(|| otherwise.clone(), |case| case.target.clone());
                }
                CompiledNode::Check {
                    name,
                    difficulty,
                    success,
                    failure,
                } => {
                    return Some(PendingCheck {
                        speaker,
                        name: name.clone(),
                        difficulty: *difficulty,
                        success: success.clone(),
                        failure: failure.clone(),
                    });
                }
            }
        }
        tracing::error!(%path, %speaker, "Dialogue exceeded the 64-step boundary limit");
        self.end();
        None
    }
}

fn eval_context<'a>(
    game: &'a GameApi,
    memory: Option<&'a DialogueMemory>,
    path: &str,
    speaker: &'a BTreeMap<String, Fact>,
) -> EvalContext<'a> {
    EvalContext {
        facts: &game.facts,
        clock: &game.clock,
        catalog: &game.catalog,
        items: &game.items,
        player: game.inventories.get("player"),
        player_equipment: game.equipment.get("player"),
        speaker,
        memory: memory.map_or(&NO_VALUES, |memory| &memory.values),
        visits: memory
            .and_then(|memory| memory.visits.get(path))
            .unwrap_or(&NO_VISITS),
    }
}

fn apply_effects(
    effects: &[Effect],
    game: &mut GameApi,
    memory: &mut DialogueMemory,
    speaker: &BTreeMap<String, Fact>,
    events: &mut Vec<DialogueEvent>,
    (uuid, path, node): (Uuid, &str, &str),
) {
    for effect in effects {
        let action = effect.eval(&eval_context(game, Some(memory), path, speaker));
        match action {
            Ok(EffectAction::Fact(key, value)) => {
                if let Err(error) = game.catalog.set_fact(&mut game.facts, &key, value) {
                    tracing::warn!(%path, %node, %error, "Dialogue fact effect was ignored");
                }
            }
            Ok(EffectAction::Memory(key, value)) => {
                if let Err(error) = game.catalog.set_memory(&mut memory.values, &key, value) {
                    tracing::warn!(%path, %node, %error, "Dialogue memory effect was ignored");
                }
            }
            Ok(EffectAction::JournalAdd(group, key)) => {
                if let Err(error) = game
                    .journal
                    .add(&game.catalog, &group, &key, BTreeMap::new())
                {
                    tracing::warn!(%path, %node, %error, "Dialogue journal effect was ignored");
                }
            }
            Ok(EffectAction::JournalStatus(group, status)) => {
                if let Err(error) = game.journal.set_status(&game.catalog, &group, status) {
                    tracing::warn!(%path, %node, %error, "Dialogue journal status effect was ignored");
                }
            }
            Ok(EffectAction::GiveItem(id, count)) => {
                let Some(item) = game.items.get(&id) else {
                    continue;
                };
                let player = game.inventories.entry("player".into()).or_default();
                let stack = ItemStack {
                    id,
                    count,
                    state: None,
                };
                if let Err(error) = player.add_exact(&stack, item.stack) {
                    tracing::warn!(%path, %node, %error, "Dialogue item grant was ignored");
                }
            }
            Ok(EffectAction::TakeItem(id, count)) => {
                let player = game.inventories.entry("player".into()).or_default();
                if player.count(&id) >= u64::from(count) {
                    player.remove(&id, count);
                } else {
                    tracing::warn!(%path, %node, %id, %count, "Dialogue item take had insufficient stock; nothing removed");
                }
            }
            Ok(EffectAction::Close(node)) => {
                memory
                    .closed
                    .entry(path.to_owned())
                    .or_default()
                    .insert(node);
            }
            Ok(EffectAction::Event(name)) => events.push(DialogueEvent {
                speaker: uuid,
                path: path.to_owned(),
                node: node.to_owned(),
                name,
            }),
            Err(error) => tracing::warn!(%path, %node, %error, "Dialogue effect was ignored"),
        }
    }
}

pub(crate) fn install(lua: &Lua) -> mlua::Result<()> {
    let api = lua.create_table()?;
    api.raw_set(
        "start",
        lua.create_function(|lua, (path, speaker): (mlua::String, AnyUserData)| {
            let speaker = speaker.borrow::<EntityHandle>()?.0;
            let path = path.to_str()?;
            with_context(lua, |context| {
                context
                    .dialogue
                    .start(
                        &path,
                        speaker,
                        &context.game,
                        &context.scene,
                        context.presentation.localization.as_ref(),
                    )
                    .map_err(mlua::Error::external)
            })
        })?,
    )?;
    api.raw_set("current", lua.create_function(|lua, ()| present(lua))?)?;
    api.raw_set(
        "continue",
        lua.create_function(|lua, ()| {
            with_context(lua, |context| {
                let revision = context.dialogue.live_revision();
                context.dialogue.enqueue(Request::Continue(revision));
                Ok(())
            })
        })?,
    )?;
    api.raw_set(
        "choose",
        lua.create_function(|lua, id: mlua::String| {
            with_context(lua, |context| {
                let revision = context.dialogue.live_revision();
                context
                    .dialogue
                    .enqueue(Request::Choose(id.to_str()?.to_owned(), revision));
                Ok(())
            })
        })?,
    )?;
    api.raw_set(
        "ask",
        lua.create_function(|lua, topic: mlua::String| {
            with_context(lua, |context| {
                let revision = context.dialogue.live_revision();
                context
                    .dialogue
                    .enqueue(Request::Ask(topic.to_str()?.to_owned(), revision));
                Ok(())
            })
        })?,
    )?;
    api.raw_set(
        "call",
        lua.create_function(
            |lua, (path, speaker, name): (mlua::String, AnyUserData, mlua::String)| {
                let speaker = speaker.borrow::<EntityHandle>()?.0;
                let (path, name) = (path.to_str()?, name.to_str()?);
                with_context(lua, |context| {
                    let localization = context.presentation.localization.as_ref();
                    let game = &mut context.game;
                    context
                        .dialogue
                        .call(&path, speaker, &name, game, &context.scene, localization)
                        .map_err(mlua::Error::external)?
                        .map(|called| called.present(lua, localization))
                        .transpose()
                })
            },
        )?,
    )?;
    api.raw_set(
        "back",
        lua.create_function(|lua, steps: Option<usize>| {
            with_context(lua, |context| {
                let revision = context.dialogue.live_revision();
                let request = Request::Back(steps.unwrap_or(1), revision);
                context.dialogue.enqueue(request);
                Ok(())
            })
        })?,
    )?;
    api.raw_set(
        "finish",
        lua.create_function(|lua, ()| {
            with_context(lua, |context| {
                context.dialogue.enqueue(Request::Finish);
                Ok(())
            })
        })?,
    )?;
    api.raw_set(
        "memory",
        lua.create_function(|lua, (speaker, name): (AnyUserData, mlua::String)| {
            let uuid = speaker.borrow::<EntityHandle>()?.0;
            let name = name.to_str()?;
            read_context(lua, |context| {
                let values = context
                    .dialogue
                    .save
                    .memories
                    .get(&uuid)
                    .map_or(&NO_VALUES, |memory| &memory.values);
                let value = context
                    .game
                    .catalog
                    .get_memory(values, &name)
                    .map_err(mlua::Error::external)?;
                fact_to_lua(lua, value)
            })
        })?,
    )?;
    api.raw_set(
        "set_memory",
        lua.create_function(
            |lua, (speaker, name, value): (AnyUserData, mlua::String, Value)| {
                let uuid = speaker.borrow::<EntityHandle>()?.0;
                let name = name.to_str()?;
                let value = match value {
                    Value::Boolean(value) => Fact::Bool(value),
                    Value::Number(value) => Fact::Number(value),
                    Value::Integer(value) => Fact::Number(value as f64),
                    Value::String(value) => Fact::String(value.to_str()?.to_owned()),
                    _ => {
                        return Err(mlua::Error::runtime(
                            "Dialogue.set_memory accepts only bool, number, and string",
                        ));
                    }
                };
                with_context(lua, |context| {
                    let set = |memory: &mut DialogueMemory| {
                        context
                            .game
                            .catalog
                            .set_memory(&mut memory.values, &name, value)
                            .map_err(mlua::Error::external)
                    };
                    match context.dialogue.save.memories.entry(uuid) {
                        Entry::Occupied(mut entry) => set(entry.get_mut()),
                        Entry::Vacant(entry) => {
                            let mut memory = DialogueMemory::default();
                            set(&mut memory)?;
                            entry.insert(memory);
                            Ok(())
                        }
                    }
                })
            },
        )?,
    )?;
    api.raw_set(
        "visits",
        lua.create_function(
            |lua, (speaker, path, node): (AnyUserData, mlua::String, mlua::String)| {
                let uuid = speaker.borrow::<EntityHandle>()?.0;
                let path = parse_path(&path.to_str()?)
                    .map_err(mlua::Error::external)?
                    .to_string();
                let node = node.to_str()?;
                read_context(lua, |context| {
                    let count = context
                        .dialogue
                        .save
                        .memories
                        .get(&uuid)
                        .and_then(|memory| memory.visits.get(&path)?.get(node.as_ref()))
                        .copied()
                        .unwrap_or(0);
                    Ok(i64::try_from(count).unwrap_or(i64::MAX))
                })
            },
        )?,
    )?;
    api.set_readonly(true);
    lua.globals().set("Dialogue", api)
}

fn present(lua: &Lua) -> mlua::Result<Option<Table>> {
    read_context(lua, |context| {
        let (Some(session), Some(active)) =
            (context.dialogue.session.as_ref(), context.dialogue.active())
        else {
            return Ok(None);
        };
        if context.scene.entity_by_uuid(active.speaker).is_none() {
            return Ok(None);
        }
        if let Content::Topics(file) = &session.content {
            return topics::present(lua, context, session, file, active);
        }
        let Some(CompiledNode::Say {
            text, args, next, ..
        }) = session.node(&active.node)
        else {
            return Ok(None);
        };
        let values = session.values(&context.scene);
        let eval = eval_context(
            &context.game,
            context.dialogue.save.memories.get(&active.speaker),
            &active.path,
            &values,
        );
        let table = lua.create_table()?;
        table.raw_set("path", active.path.as_str())?;
        table.raw_set(
            "speaker",
            lua.create_userdata(EntityHandle(active.speaker))?,
        )?;
        table.raw_set("node", active.node.as_str())?;
        table.raw_set("text", text.as_deref())?;
        table.raw_set("args", arguments(lua, args, &eval)?)?;
        // The one that was taken stays, whatever its effects have changed.
        let rows = |choices: &[CompiledChoice], taken: Option<&str>| {
            let rows = lua.create_table()?;
            for choice in choices {
                let dialogue = &context.dialogue;
                if taken != Some(choice.id.as_str())
                    && !dialogue.visible(session, choice, &context.game, &values)
                {
                    continue;
                }
                let row = lua.create_table()?;
                row.raw_set("id", choice.id.as_str())?;
                row.raw_set("text", choice.text.as_str())?;
                row.raw_set("args", arguments(lua, &choice.args, &eval)?)?;
                rows.raw_push(row)?;
            }
            Ok::<_, mlua::Error>(rows)
        };
        let choices = match next {
            CompiledContinuation::Choices(choices) => choices.as_slice(),
            _ => &[],
        };
        table.raw_set("choices", rows(choices, None)?)?;
        // A node with choices and no text of its own goes on with this text.
        let is_menu = |node: &CompiledNode| {
            matches!(
                node,
                CompiledNode::Say {
                    text: None,
                    next: CompiledContinuation::Choices(_),
                    ..
                }
            )
        };
        let next_is_menu = match next {
            CompiledContinuation::Next(target) => session.node(target).is_some_and(is_menu),
            _ => false,
        };
        table.raw_set("next_is_menu", next_is_menu)?;
        table.raw_set("depth", context.dialogue.menus().count())?;
        if let Some((_, step, choices)) = context.dialogue.menus().next_back() {
            let previous = lua.create_table()?;
            previous.raw_set("node", step.node.as_str())?;
            previous.raw_set("chosen", step.choice.as_str())?;
            previous.raw_set("choices", rows(choices, Some(&step.choice))?)?;
            table.raw_set("previous", previous)?;
        }
        table.raw_set(
            "can_continue",
            !matches!(next, CompiledContinuation::Choices(_)),
        )?;
        if let Some(check) = &active.check {
            let row = lua.create_table()?;
            row.raw_set("name", check.name.as_str())?;
            row.raw_set("difficulty", check.difficulty)?;
            row.raw_set("success", check.success)?;
            table.raw_set("check", row)?;
        }
        Ok(Some(table))
    })
}

fn arguments(
    lua: &Lua,
    args: &BTreeMap<String, Expr>,
    context: &EvalContext<'_>,
) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    for (name, expr) in args {
        if let Ok(value) = expr.eval(context) {
            table.raw_set(name.as_str(), fact_to_lua(lua, &value)?)?;
        }
    }
    Ok(table)
}

fn fact_to_lua(lua: &Lua, value: &Fact) -> mlua::Result<Value> {
    Ok(match value {
        Fact::Bool(value) => Value::Boolean(*value),
        Fact::Number(value) => Value::Number(*value),
        Fact::String(value) => Value::String(lua.create_string(value)?),
    })
}
