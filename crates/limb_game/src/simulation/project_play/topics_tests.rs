use std::path::Path;

use limb_core::logging::LogBuffer;
use tracing_subscriber::prelude::*;

use super::*;

/// The sample project of `limb_topics` runs in the engine: a town with a quest.
const SAMPLE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../limb_topics/tests/sample");
const TOPICS: &str = "topics/saltmere.topics.ron";
const TESTED: &str = "topics/test.topics.ron";

/// Runs one command a frame and writes down what the player sees.
const DRIVER: &str = r#"
local function show(current)
    local seen = { current.topic .. "/" .. current.node .. ": " .. Loc.t(current.text, current.args) }
    local text = Loc.t(current.text, current.args)
    for _, link in current.links do
        table.insert(seen, "link " .. link.id .. "=" .. string.sub(text, link.first, link.last))
    end
    for _, choice in current.choices do
        table.insert(seen, "choice " .. choice.id .. "=" .. Loc.t(choice.text, choice.args))
    end
    for _, topic in current.topics do
        table.insert(seen, "topic " .. topic.id .. "=" .. Loc.t(topic.text))
    end
    if current.can_continue then
        table.insert(seen, "over")
    end
    return table.concat(seen, "\n")
end

return {
    on_update = function(self)
        local op, value = string.match(State.get("op") or "", "^(%S*)%s*(.*)$")
        if op == "start" then
            local name, path = string.match(value, "^(%S+)%s*(.*)$")
            path = if path == "" then "topics/saltmere.topics.ron" else path
            State.set("started", Dialogue.start(path, Scene.find_by_name(name)))
        elseif op == "ask" then
            Dialogue.ask(value)
        elseif op == "choose" then
            Dialogue.choose(value)
        elseif op == "continue" then
            Dialogue.continue()
        elseif op == "finish" then
            Dialogue.finish()
        elseif op == "language" then
            Loc.set_language(value)
        elseif op == "call" then
            local path, name, call = string.match(value, "^(%S+)%s+(%S+)%s+(%S+)$")
            local ok, line = pcall(Dialogue.call, path, Scene.find_by_name(name), call)
            State.set("called", if not ok then "error"
                elseif line == nil then ""
                else line.topic .. "/" .. line.node .. ": " .. Loc.t(line.text, line.args))
        end
        State.set("op", "")
        local current = Dialogue.current()
        State.set("seen", if current == nil then ""
            elseif current.topics == nil then current.node
            else show(current))
    end,
}
"#;

fn copy(from: &Path, to: &Path) -> Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy(&entry.path(), &target)?;
        } else {
            fs::write(target, fs::read(entry.path())?)?;
        }
    }
    Ok(())
}

struct Town {
    files: Fixture,
    game: Simulation,
}

impl Town {
    fn new() -> Result<Self> {
        Self::with("(version: 1, topics: {})", "")
    }

    /// The sample with one more file of topics.
    fn with(topics: &str, texts: &str) -> Result<Self> {
        let mut files = Fixture::new()?;
        let root = files._temp.path().join("saltmere");
        copy(Path::new(SAMPLE), &root)?;
        fs::write(root.join("assets").join(TESTED), topics)?;
        for language in ["en", "ru"] {
            fs::write(
                root.join("locales").join(language).join("topics-test.ftl"),
                texts,
            )?;
        }
        fs::write(root.join("assets/scripts/driver.luau"), DRIVER)?;
        files.project = Project::open(&root)?;
        files.assets = AssetServer::with_root(files.project.assets_root())?;
        files.store = SlotStore::new(files.slots.clone(), files.project.id().to_owned());
        let mut scene = SceneFile::read(files.project.startup_scene_path())?.into_scene(
            &mut limb_scene::DeserializeContext::new(&mut files.assets),
            &ComponentRegistry::new(),
        )?;
        let driver = tagged(&mut scene, "driver")?;
        let script = limb_scene::ScriptComponent::new("scripts/driver.luau");
        scene.set_script(driver, script)?;
        let game = files.simulation(scene);
        Ok(Self { files, game })
    }

    /// Do something and look at what it leads to.
    fn step(&mut self, op: &str) -> Result<String> {
        for op in [op, ""] {
            let facts = &mut self.game.context_mut().game.facts;
            facts.set("op", Fact::String(op.into()))?;
            self.game.tick_project_with_input(
                Duration::ZERO,
                &mut self.files.assets,
                &mut InputState::default(),
            )?;
            let driver = self.game.scene().find_unique_by_name("driver");
            assert!(!driver.is_some_and(|it| self.game.is_script_faulted(it)));
        }
        self.text("seen")
    }

    fn text(&self, fact: &str) -> Result<String> {
        match self.game.facts().get(fact)? {
            Some(Fact::String(text)) => Ok(text.clone()),
            other => anyhow::bail!("{fact} is {other:?}"),
        }
    }

    fn known(&self, path: &str) -> Vec<&str> {
        let known = self.game.known_topics().get(path);
        known.into_iter().flatten().map(String::as_str).collect()
    }

    fn command(&mut self, command: &GameCommand) -> Result<()> {
        self.game
            .apply_game_command(command, &mut self.files.assets)?;
        Ok(())
    }
}

#[test]
fn a_talk_teaches_topics_and_its_quest_can_be_done() -> Result<()> {
    let mut town = Town::new()?;
    // The name of the speaker is the key of a text.
    assert_eq!(
        town.step("start Mira")?,
        "greeting/mira_first: You are new here. I am Mira, I make nets. Everybody has some news these days, just ask.\n\
         link news=news\n\
         topic news=news"
    );
    // The same words in another language, with the name in another case.
    let russian = town.step("language ru")?;
    assert!(russian.contains("Мира"), "{russian}");
    assert!(russian.contains("link news=новости"), "{russian}");
    town.step("language en")?;

    let news = town.step("ask news")?;
    assert!(news.starts_with("news/dark: "), "{news}");
    // Sorted by their names, not by their IDs.
    assert!(
        news.ends_with(
            "topic harbor_master=harbor master\ntopic news=news\ntopic lighthouse=old lighthouse"
        ),
        "{news}"
    );
    assert_eq!(town.known(TOPICS), ["harbor_master", "lighthouse", "news"]);
    assert_eq!(town.step("finish")?, "");

    town.step("start Bram")?;
    let task = town.step("ask lighthouse")?;
    assert!(task.starts_with("lighthouse/task: "), "{task}");
    town.step("finish")?;
    town.game
        .context_mut()
        .game
        .inventories
        .entry("player".into())
        .or_default()
        .add("coin", 10, None, 100)?;

    town.step("start Agna")?;
    let offer = town.step("ask lens")?;
    // While a reply is awaited, nothing can be asked.
    assert_eq!(
        offer,
        "lens/offer: It is yours for thirty coins.\n\
         choice buy=Here are your coins.\n\
         choice refuse=I will not pay a thief."
    );
    assert_eq!(town.step("ask news")?, offer);
    let few = town.step("choose buy")?;
    assert!(few.starts_with("lens/too_few: "), "{few}");
    let player = town.game.context_mut().game.inventories.get_mut("player");
    player.context("the player")?.add("coin", 20, None, 100)?;
    assert_eq!(town.step("choose again")?, offer);
    let sold = town.step("choose buy")?;
    assert!(
        sold.starts_with("lens/sold: ") && sold.ends_with("\nover"),
        "{sold}"
    );
    assert_eq!(town.step("continue")?, "");

    let inventory = &town.game.context().game.inventories["player"];
    assert_eq!((inventory.count("coin"), inventory.count("lens")), (0, 1));
    assert_eq!(town.game.context().game.journal.all_entries().len(), 2);
    town.command(&GameCommand::NewGame)?;
    assert!(town.known(TOPICS).is_empty());
    Ok(())
}

#[test]
fn a_slot_keeps_the_talk_and_the_topics() -> Result<()> {
    let mut town = Town::new()?;
    town.step("start Mira")?;
    town.step("ask news")?;
    town.step("finish")?;
    town.step("start Bram")?;
    town.step("ask lighthouse")?;
    town.step("finish")?;
    town.step("start Agna")?;
    let offer = town.step("ask lens")?;
    let visits = town.game.dialogue_memories().clone();
    town.command(&save("talk"))?;
    town.step("choose refuse")?;
    town.command(&GameCommand::NewGame)?;
    assert!(town.known(TOPICS).is_empty());
    town.command(&load("talk"))?;
    assert_eq!(town.step("")?, offer);
    assert_eq!(town.game.dialogue_memories(), &visits);
    assert_eq!(
        town.known(TOPICS),
        ["harbor_master", "lens", "lighthouse", "news", "watch"]
    );

    // An answer that is gone ends the talk, and the rest of the slot is read.
    let file = town.files.project.assets_root().join(TOPICS);
    let source = fs::read_to_string(&file)?;
    fs::write(&file, source.replace("\"offer\"", "\"bargain\""))?;
    std::thread::sleep(Duration::from_millis(280));
    town.command(&load("talk"))?;
    assert!(town.game.dialogue().is_none());
    assert_eq!(town.known(TOPICS).len(), 5);
    Ok(())
}

const TEST: &str = r#"(
    version: 1,
    args: {"coins": "item(\"coin\")", "who": "speaker.name"},
    topics: {
        "greeting": (kind: Greeting, answers: [
            (id: "hello", conditions: ["speaker.role != \"harbor_master\""], effects: ["give_item(\"coin\", 5)"],
                choices: [
                    (id: "nowhere", to: [Answer("locked")]),
                    (id: "graph", to: [Answer("leads")]),
                ]),
            (id: "locked", reply: true, conditions: ["false"]),
            (id: "leads", reply: true, then: Dialogue("dialogues/test.dialogue.ron")),
        ]),
        "bell": (answers: [(id: "bell")]),
        "shout": (kind: Call, answers: [
            (id: "first", conditions: ["visits(\"first\") < 1"], effects: ["event(\"heard\")", "mem.met = true"], opens: ["bell"]),
            (id: "stranger", conditions: ["not mem.met"]),
        ]),
    },
)"#;
const TEXTS: &str = "\
topics-test-greeting-hello = You had { $coins } coins. The bell rings.
topics-test-greeting-hello-nowhere = And you had { $coins }.
topics-test-greeting-hello-graph = Tell me more.
topics-test-greeting-locked = Locked.
topics-test-greeting-leads = Listen.
topics-test-bell-name = bell
topics-test-bell-bell = It is loud.
topics-test-shout-name = Shout
topics-test-shout-first = Hey! I am { $who }.
topics-test-shout-stranger = Who are you?
";

#[test]
fn a_reply_can_lead_nowhere_or_to_a_graph() -> Result<()> {
    let mut town = Town::with(TEST, TEXTS)?;
    let graph = town.files.project.assets_root().join("dialogues");
    fs::create_dir_all(&graph)?;
    fs::write(
        graph.join("test.dialogue.ron"),
        r#"(version: 1, start: "a", nodes: {"a": Say(next: End)})"#,
    )?;
    // The text is about how things were before the effects of the answer.
    assert_eq!(
        town.step(&format!("start Mira {TESTED}"))?,
        "greeting/hello: You had 0 coins. The bell rings.\n\
         choice nowhere=And you had 5.\n\
         choice graph=Tell me more."
    );
    let open = "greeting/hello: You had 0 coins. The bell rings.\nlink bell=bell\ntopic bell=bell";
    assert_eq!(town.step("choose nowhere")?, open);
    town.command(&save("open"))?;
    town.step("finish")?;
    town.command(&load("open"))?;
    assert_eq!(town.step("")?, open);
    assert_eq!(
        town.step("ask bell")?,
        "bell/bell: It is loud.\ntopic bell=bell"
    );
    town.step("finish")?;

    town.step(&format!("start Mira {TESTED}"))?;
    assert_eq!(town.step("choose graph")?, "greeting/leads: Listen.\nover");
    assert_eq!(town.step("continue")?, "a");
    assert_eq!(town.step("continue")?, "");

    // Somebody without a greeting does not talk.
    town.step(&format!("start Bram {TESTED}"))?;
    assert_eq!(town.game.facts().get("started")?, Some(&Fact::Bool(false)));
    assert!(town.game.dialogue().is_none());
    Ok(())
}

#[test]
fn a_script_asks_for_a_line_by_name() -> Result<()> {
    let mut town = Town::with(TEST, TEXTS)?;
    let call = |town: &mut Town, person: &str, name: &str| {
        town.step(&format!("call {TESTED} {person} {name}"))?;
        town.text("called")
    };
    assert_eq!(
        call(&mut town, "Mira", "shout")?,
        "shout/first: Hey! I am Mira."
    );
    assert_eq!(town.known(TESTED), ["bell"]);
    assert_eq!(call(&mut town, "Mira", "shout")?, "");
    assert_eq!(
        call(&mut town, "Bram", "shout")?,
        "shout/first: Hey! I am Bram."
    );
    // A mistake in a name is no silence.
    assert_eq!(call(&mut town, "Mira", "shuot")?, "error");
    assert_eq!(call(&mut town, "Mira", "bell")?, "error");
    assert!(town.game.dialogue().is_none());
    Ok(())
}

#[test]
fn edits_of_topics_reach_a_talk() -> Result<()> {
    let mut town = Town::with(TEST, TEXTS)?;
    let file = town.files.project.assets_root().join(TESTED);
    town.step(&format!("start Mira {TESTED}"))?;
    let edit = |town: &mut Town, source: &str| -> Result<String> {
        fs::write(&file, source)?;
        std::thread::sleep(Duration::from_millis(280));
        town.step("")
    };
    let changed = TEST.replace("(id: \"nowhere\"", "(id: \"away\"");
    let seen = edit(&mut town, &changed)?;
    assert!(seen.contains("choice away="), "{seen}");
    let log = LogBuffer::new(16);
    let subscriber = tracing_subscriber::registry().with(log.clone());
    tracing::subscriber::with_default(subscriber, || -> Result<()> {
        // A broken file leaves the talk as it was, and tells that once.
        assert_eq!(edit(&mut town, "(version: 1,")?, seen);
        assert_eq!(edit(&mut town, "(version: 1,")?, seen);
        let kept = log.snapshot();
        let kept = kept
            .iter()
            .filter(|it| it.message.contains("last valid topics"));
        assert_eq!(kept.count(), 1);
        // An expression that cannot be read is told too.
        edit(
            &mut town,
            &changed.replace("speaker.role !=", "speaker.role ~="),
        )?;
        assert!(
            log.snapshot()
                .iter()
                .any(|it| it.message.contains("Broken expression"))
        );
        assert_eq!(edit(&mut town, &TEST.replace("\"hello\"", "\"hi\""))?, "");
        Ok(())
    })?;
    assert!(town.game.dialogue().is_none());
    Ok(())
}
