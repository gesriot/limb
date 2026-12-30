//! The sample project: it is clean, its files are as the editor writes them,
//! and its quest can be played.

use std::{error::Error, fs, path::Path};

use limb_project::Project;
use limb_topics::{Catalog, Conversation, Library, Line, Simulation, Topics, check, files};

type Tested<T = ()> = Result<T, Box<dyn Error>>;

const SAMPLE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/sample");
const TOPICS: &str = "topics/saltmere.topics.ron";

fn open() -> Tested<(Project, Topics, Catalog)> {
    let project = Project::open(SAMPLE)?;
    let topics = files::open(&project, &TOPICS.parse()?)?;
    let catalog = Catalog::read(&project);
    Ok((project, topics, catalog))
}

fn copy(from: &Path, to: &Path) -> std::io::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy(&entry.path(), &target)?;
        } else {
            fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

#[test]
fn the_sample_has_no_problems() -> Tested {
    let (_, topics, catalog) = open()?;
    assert_eq!(catalog.warnings, Vec::<String>::new());
    assert_eq!(check(&topics, &catalog), []);
    assert_eq!(catalog.people.len(), 5);
    Ok(())
}

#[test]
fn saving_the_sample_changes_nothing() -> Tested {
    let (_, topics, _) = open()?;
    let folder = tempfile::tempdir()?;
    copy(Path::new(SAMPLE), folder.path())?;
    let project = Project::open(folder.path())?;
    let files = [
        "assets/topics/saltmere.topics.ron",
        "locales/en/topics-saltmere.ftl",
        "locales/ru/topics-saltmere.ftl",
    ];
    // Saving leaves a file alone when it would be the same.
    for file in files {
        fs::remove_file(folder.path().join(file))?;
    }
    files::save(&project, &TOPICS.parse()?, &topics)?;
    for file in files {
        let read = |root: &Path| fs::read_to_string(root.join(file));
        let sample = read(Path::new(SAMPLE))?.replace("\r\n", "\n");
        assert_eq!(read(folder.path())?, sample, "{file}");
    }
    Ok(())
}

struct Play {
    library: Library,
    catalog: Catalog,
    game: Simulation,
    talk: Conversation,
    language: &'static str,
}

impl Play {
    fn new(language: &'static str) -> Tested<Self> {
        let (_, topics, catalog) = open()?;
        Ok(Self {
            library: Library::new(topics, language),
            catalog,
            game: Simulation::default(),
            talk: Conversation::default(),
            language,
        })
    }

    /// Returns the ID of the answer.
    fn said(&mut self, line: Option<Line>) -> Tested<String> {
        let line = line.ok_or("nothing to say")?;
        let text = line.answer.text.get(self.language).to_owned();
        let (catalog, library) = (&self.catalog, &self.library);
        let text = self.game.fill(catalog, library, self.language, &text);
        for done in self.game.carry_out(catalog, &line) {
            done?;
        }
        self.game.hear(catalog, library, &text);
        Ok(line.answer.id)
    }

    fn meet(&mut self, person: &str) -> Tested<String> {
        self.game.meet(&self.catalog, person);
        let greeting = self.library.greet(&self.game.host(&self.catalog));
        let (talk, line) = greeting.ok_or("no greeting")?;
        self.talk = talk;
        self.said(Some(line))
    }

    fn topics(&self) -> Vec<String> {
        self.game.topics(&self.catalog, &self.library, &self.talk)
    }

    fn ask(&mut self, topic: &str) -> Tested<String> {
        assert!(self.topics().iter().any(|it| it == topic), "{topic}");
        let host = self.game.host(&self.catalog);
        let line = self.talk.ask(&self.library, &host, topic);
        self.said(line)
    }

    fn choose(&mut self, choice: &str) -> Tested<String> {
        let host = self.game.host(&self.catalog);
        let line = self.talk.choose(&self.library, &host, choice);
        self.said(line)
    }
}

#[test]
fn the_quest_can_be_played_in_every_language() -> Tested {
    for language in ["en", "ru"] {
        let mut play = Play::new(language)?;
        assert_eq!(play.meet("Mira")?, "mira_first");
        assert_eq!(play.ask("news")?, "dark");
        assert_eq!(play.topics(), ["harbor_master", "lighthouse", "news"]);
        assert_eq!(play.meet("Mira")?, "mira");

        assert_eq!(play.meet("Bram")?, "guard_hello");
        assert_eq!(play.ask("lighthouse")?, "task");
        assert_eq!(play.ask("lens")?, "guard_lens");

        play.game.set_item("coin", 10);
        assert_eq!(play.meet("Agna")?, "agna_hello");
        assert_eq!(play.ask("lens")?, "offer");
        assert_eq!(play.choose("buy")?, "too_few");
        play.game.set_item("coin", 30);
        assert_eq!(play.choose("again")?, "offer");
        assert_eq!(play.choose("buy")?, "sold");
        assert!(play.talk.end().is_some());

        assert_eq!(play.meet("Bram")?, "guard_hello");
        assert_eq!(play.ask("lens")?, "back");
        assert_eq!(play.ask("watch")?, "invites");
        assert_eq!(play.choose("join")?, "joins");
        assert_eq!(play.game.items.count("coin"), 80);
        assert_eq!(play.game.journal.all_entries().len(), 3);

        assert_eq!(play.meet("Odo")?, "member_hello");
        assert_eq!(play.ask("news")?, "light_again");
        play.game.set_hour(23);
        assert_eq!(play.meet("Pip")?, "late");
    }
    Ok(())
}

#[test]
fn a_game_can_ask_for_a_line_by_name() -> Tested {
    let mut play = Play::new("en")?;
    let mut call = |person: &str, name: &str| {
        play.game.meet(&play.catalog, person);
        let line = play.library.call(&play.game.host(&play.catalog), name);
        line.map(|line| line.answer.id)
    };
    assert_eq!(
        call("Odo", "notices_player").as_deref(),
        Some("guard_notices")
    );
    assert_eq!(
        call("Pip", "notices_player").as_deref(),
        Some("child_notices")
    );
    assert_eq!(call("Mira", "notices_player"), None);
    assert_eq!(call("Mira", "refuse_trade"), None);
    Ok(())
}
