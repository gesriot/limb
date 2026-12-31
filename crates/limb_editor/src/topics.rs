//! Topics as a document of the editor. `limb_topics_ui` draws the panel; here
//! are its file, the questions about unsaved edits and the sound.

use anyhow::{Result, ensure};
use egui::{Button, Key, KeyboardShortcut, Modifiers, Ui};
use limb_assets::AssetPath;
use limb_audio::{AudioMixer, VoiceOptions};
use limb_project::Project;
use limb_topics::{Catalog, Keys, Place, Topics, files, slug};
use limb_topics_ui::{Editor, Request};

use crate::dialogue;

const UNDO: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::Z);
const REDO: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::Y);
const REDO_SHIFT: KeyboardShortcut =
    KeyboardShortcut::new(Modifiers::COMMAND.plus(Modifiers::SHIFT), Key::Z);
const FIND: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::F);
const TALK: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::T);

pub(crate) fn is_topics(address: &AssetPath) -> bool {
    !address.is_builtin() && address.to_string().ends_with(files::EXTENSION)
}

struct Document {
    address: AssetPath,
    keys: Keys,
    topics: Topics,
    /// The content of the files.
    saved: Option<Topics>,
    /// What the rest of the project has.
    catalog: Catalog,
    panel: Editor,
    /// The frame that showed it last.
    shown: u64,
}

impl Document {
    fn open(project: &Project, address: AssetPath, is_new: bool) -> Result<Self> {
        let topics = if is_new {
            ensure!(
                !files::exists(project, &address),
                "{address} is there already"
            );
            let mut topics = Topics::default();
            topics.args.insert("speaker".into(), "speaker.name".into());
            topics
        } else {
            files::open(project, &address)?
        };
        Ok(Self {
            keys: Keys::new(&address),
            catalog: Catalog::read(project).without(&address),
            saved: (!is_new).then(|| topics.clone()),
            panel: Editor::default(),
            shown: 0,
            address,
            topics,
        })
    }

    fn dirty(&self) -> bool {
        match &self.saved {
            Some(saved) => *saved != self.topics,
            // An empty new file is not worth a question.
            None => self.topics.answers().next().is_some() || self.topics.topics().count() > 1,
        }
    }

    /// Look again at facts, items, people and texts of the project.
    fn reread(&mut self, project: &Project) {
        self.catalog = Catalog::read(project).without(&self.address);
        self.panel.refresh();
    }

    fn go_to(&mut self, node: &str) {
        let (topic, answer) = match node.split_once('/') {
            Some((topic, answer)) => (topic, Some(answer.to_owned())),
            None => (node, None),
        };
        let place = Place {
            topic: Some(topic.to_owned()),
            answer,
            ..Place::default()
        };
        self.panel.go_to(&self.topics, &place);
    }
}

struct OpenRequest {
    address: AssetPath,
    /// `topic` or `topic/answer`.
    node: Option<String>,
    is_new: bool,
}

#[derive(Default)]
pub(crate) struct TopicsEditor {
    doc: Option<Document>,
    /// The name of a new file while it is typed.
    new_name: Option<String>,
    pending: Option<OpenRequest>,
    error: Option<String>,
    /// A dialogue graph that was asked for. It has a tab of its own.
    graph: Option<AssetPath>,
    mixer: Option<AudioMixer>,
}

impl TopicsEditor {
    pub(crate) fn is_dirty(&self) -> bool {
        self.doc.as_ref().is_some_and(Document::dirty)
    }

    /// The open file, if it has unsaved edits.
    pub(crate) fn unsaved(&self) -> Option<String> {
        let document = self.doc.as_ref().filter(|doc| doc.dirty())?;
        Some(document.address.to_string())
    }

    /// Another version of a file took its place on the disk.
    pub(crate) fn reread(&mut self, project: &Project, address: &AssetPath) {
        if self.doc.as_ref().is_some_and(|doc| doc.address == *address) {
            self.open_at(project, address.clone(), None);
        }
    }

    pub(crate) fn open_at(&mut self, project: &Project, address: AssetPath, node: Option<String>) {
        let request = OpenRequest {
            address,
            node,
            is_new: false,
        };
        self.request(project, request);
    }

    pub(crate) fn take_graph(&mut self) -> Option<AssetPath> {
        self.graph.take()
    }

    pub(crate) fn new_topics(&mut self) {
        self.new_name = Some(String::new());
    }

    fn create(&mut self, project: &Project, name: &str) {
        let name = slug(name, |_| false);
        match format!("{}/{name}{}", files::FOLDER, files::EXTENSION).parse() {
            Ok(address) => {
                let request = OpenRequest {
                    address,
                    node: None,
                    is_new: true,
                };
                self.request(project, request);
            }
            Err(error) => self.report("New topics", error.into()),
        }
    }

    fn request(&mut self, project: &Project, next: OpenRequest) {
        if let Some(doc) = &mut self.doc {
            if doc.address == next.address
                && let Some(node) = &next.node
            {
                return doc.go_to(node);
            }
            if doc.dirty() {
                self.pending = Some(next);
                return;
            }
        }
        self.replace(project, next);
    }

    fn replace(&mut self, project: &Project, next: OpenRequest) {
        match Document::open(project, next.address, next.is_new) {
            Ok(mut doc) => {
                if let Some(node) = next.node {
                    doc.go_to(&node);
                }
                self.doc = Some(doc);
                self.error = None;
            }
            Err(error) => self.report("Open topics", error),
        }
    }

    fn report(&mut self, operation: &str, error: anyhow::Error) {
        tracing::error!(operation, error = %format_args!("{error:#}"), "Topics editor operation failed");
        self.error = Some(format!("{operation}: {error:#}"));
    }

    pub(crate) fn save_open(&mut self, project: &Project) -> bool {
        let Some(doc) = &mut self.doc else {
            return false;
        };
        match files::save(project, &doc.address, &doc.topics) {
            Ok(()) => {
                doc.saved = Some(doc.topics.clone());
                self.error = None;
                true
            }
            Err(error) => {
                self.report("Save topics", error.into());
                false
            }
        }
    }

    /// Returns whether files were written. `focused` tells whether the keys
    /// are for this tab.
    pub(crate) fn show(&mut self, ui: &mut Ui, project: &Project, focused: bool) -> bool {
        self.questions(ui, project);
        let Some(doc) = &mut self.doc else {
            ui.label("Select a .topics.ron file or choose New > Topics in Asset Browser.");
            ui.weak(
                "Topics are for the people of a town: they share answers and know the news. \
                 A staged scene is easier as a dialogue graph.",
            );
            return false;
        };
        // Whoever comes back to the tab may have changed the project meanwhile.
        let frame = ui.ctx().cumulative_frame_nr();
        if doc.shown != 0 && doc.shown + 1 < frame {
            doc.reread(project);
        }
        doc.shown = frame;

        let save = toolbar(ui, project, doc, focused);
        ui.separator();
        let Document {
            panel,
            topics,
            catalog,
            keys,
            ..
        } = doc;
        for request in panel.show(ui, topics, catalog, keys, focused) {
            match request {
                Request::Play(sound) => self.play(project, &sound),
                Request::Open(path) => match path.parse() {
                    Ok(address) if dialogue::is_dialogue(&address) => self.graph = Some(address),
                    Ok(address) => self.open_at(project, address, None),
                    Err(error) => self.report("Open topics", error.into()),
                },
                Request::New(name) => self.create(project, &name),
            }
        }
        if let Some(mixer) = &mut self.mixer {
            mixer.update();
            if mixer.active_voice_count() > 0 {
                let soon = std::time::Duration::from_millis(50);
                ui.ctx().request_repaint_after(soon);
            }
        }
        save && self.save_open(project)
    }

    /// The name of a new file, unsaved edits and the last error.
    fn questions(&mut self, ui: &mut Ui, project: &Project) {
        if let Some(mut name) = self.new_name.take() {
            let (create, cancel) = ui
                .horizontal(|ui| {
                    ui.label("Name of the new topics file");
                    let enter = ui.text_edit_singleline(&mut name).lost_focus()
                        && ui.input(|input| input.key_pressed(Key::Enter));
                    let some = !name.trim().is_empty();
                    let create = ui.add_enabled(some, Button::new("Create")).clicked();
                    (create || enter && some, ui.button("Cancel").clicked())
                })
                .inner;
            if create {
                self.create(project, &name);
            } else if !cancel {
                self.new_name = Some(name);
            }
        }
        if self.pending.is_some() {
            ui.horizontal_wrapped(|ui| {
                ui.strong("These topics have unsaved edits.");
                if ui.button("Discard edits and open").clicked()
                    && let Some(next) = self.pending.take()
                {
                    self.replace(project, next);
                }
                if ui.button("Keep editing").clicked() {
                    self.pending = None;
                }
            });
        }
        if let Some(error) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
    }

    fn play(&mut self, project: &Project, sound: &str) {
        match sound.parse() {
            Ok(path) => {
                // A mixer of its own, so the next sound cuts the last one off.
                let mut mixer = AudioMixer::new(project.assets_root().to_owned());
                mixer.play(&path, VoiceOptions::default());
                self.mixer = Some(mixer);
            }
            Err(error) => self.report("Play a sound", error.into()),
        }
    }
}

/// Returns whether to save.
fn toolbar(ui: &mut Ui, project: &Project, doc: &mut Document, focused: bool) -> bool {
    let first_pass = ui.ctx().current_pass_index() == 0;
    let pressed = |ui: &mut Ui, keys: &KeyboardShortcut| {
        focused && first_pass && ui.input_mut(|input| input.consume_shortcut(keys))
    };
    // The longer one first: the shorter one matches it too.
    let redo_keys = pressed(ui, &REDO_SHIFT) || pressed(ui, &REDO);
    let undo_keys = pressed(ui, &UNDO);
    let find_keys = pressed(ui, &FIND);
    let talk_keys = pressed(ui, &TALK);
    ui.horizontal_wrapped(|ui| {
        let save = ui.button("Save Topics").clicked();
        let (undo, redo) = (doc.panel.undo_label(), doc.panel.redo_label());
        let step = |ui: &mut Ui, name: &str, step: Option<&str>| {
            let button = ui.add_enabled(step.is_some(), Button::new(name));
            button.on_hover_text(step.unwrap_or_default()).clicked()
        };
        if step(ui, "Undo", undo) || undo_keys {
            doc.panel.undo(&mut doc.topics);
        }
        if step(ui, "Redo", redo) || redo_keys {
            doc.panel.redo(&mut doc.topics);
        }
        ui.separator();
        let keys = |ui: &Ui, keys| ui.ctx().format_shortcut(keys);
        let talk = ui.button("Talk").on_hover_text(format!(
            "Try the talk with one of the people without starting the game ({})",
            keys(ui, &TALK)
        ));
        if talk.clicked() || talk_keys {
            doc.panel.show_talk(&doc.topics, &doc.catalog);
        }
        let find = ui.button("Find").on_hover_text(keys(ui, &FIND));
        if find.clicked() || find_keys {
            doc.panel.show_find();
        }
        let reread = ui.button("Read Project Again");
        if reread
            .on_hover_text("Facts, items, people and texts that changed outside of this tab")
            .clicked()
        {
            doc.reread(project);
        }
        ui.strong(doc.address.to_string());
        if doc.dirty() {
            ui.weak("Unsaved");
        }
        save
    })
    .inner
}

#[cfg(test)]
mod tests {
    use std::fs;

    use egui::{Event, Modifiers};
    use limb_core::logging::LogBuffer;
    use limb_topics::{Answer, GREETING, Text};

    use super::*;
    use crate::{state::EditorState, test_window::Window};

    fn answer(text: &str) -> Answer {
        Answer {
            text: Text::new("en", text),
            ..Answer::default()
        }
    }

    #[test]
    fn topics_are_made_saved_and_opened_at_a_problem() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let project = Project::create(temp.path(), "Port Town", None)?;
        let mut editor = TopicsEditor::default();
        editor.create(&project, "Night watch");
        // An empty new file asks nothing.
        assert_eq!((editor.is_dirty(), &editor.error), (false, &None));
        let doc = editor.doc.as_mut().expect("the file was made");
        assert_eq!(doc.address.to_string(), "topics/night_watch.topics.ron");
        doc.topics.insert_answer(GREETING, None, answer("Halt!"));
        doc.topics
            .insert_answer(GREETING, None, answer("You again"));
        let last = doc
            .topics
            .answers()
            .last()
            .expect("two answers")
            .1
            .id
            .clone();
        assert!(editor.is_dirty() && editor.save_open(&project) && !editor.is_dirty());

        // The name is taken now.
        editor.create(&project, "night watch");
        assert!(editor.error.is_some());

        let doc = editor.doc.as_mut().expect("it is still open");
        doc.topics
            .insert_answer(GREETING, None, answer("Good night"));
        editor.create(&project, "Harbor");
        assert!(editor.pending.is_some(), "unsaved edits wait for an answer");
        let watch: AssetPath = "topics/night_watch.topics.ron".parse()?;
        assert_eq!(editor.unsaved(), Some(watch.to_string()));

        // A problem of the open file does not throw the edits away.
        let node = format!("{GREETING}/{last}");
        editor.open_at(&project, watch.clone(), Some(node));
        let doc = editor.doc.as_ref().expect("it is still open");
        assert_eq!(doc.panel.place().answer, Some(last));
        assert!(editor.is_dirty());

        let mut again = TopicsEditor::default();
        again.open_at(&project, watch.clone(), None);
        let doc = again.doc.as_ref().expect("the saved file");
        assert_eq!(doc.topics.answers().count(), 2);
        // A file that is replaced on the disk is shown anew.
        let file = project.assets_root().join(watch.to_string());
        let source = fs::read_to_string(&file)?;
        fs::write(&file, source.replace("speaker.name", "speaker.role"))?;
        again.reread(&project, &watch);
        let doc = again.doc.as_ref().expect("the replaced file");
        assert_eq!(doc.topics.args["speaker"], "speaker.role");
        Ok(())
    }

    #[test]
    fn keys_go_only_to_the_focused_tab() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let project = Project::create(temp.path(), "Port Town", None)?;
        let address: AssetPath = "topics/port.topics.ron".parse()?;
        let mut topics = Topics::default();
        topics.insert_answer(GREETING, None, answer("Halt!"));
        topics.insert_answer(GREETING, None, answer("You again"));
        files::save(&project, &address, &topics)?;

        let mut state = EditorState::open_project(project, LogBuffer::new(8))?;
        let mut window = Window::new();
        let mut frame = |events| {
            let picture = window.frame(&mut state, events);
            window.frame(&mut state, Vec::new());
            picture
        };
        let press = |key, modifiers| {
            vec![Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers,
            }]
        };
        let click = |pos| {
            [true, false].map(|pressed| {
                let button = Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                };
                vec![Event::PointerMoved(pos), button]
            })
        };
        let double_click = |frame: &mut dyn FnMut(Vec<Event>) -> crate::test_window::Picture,
                            pos| {
            for events in click(pos).into_iter().chain(click(pos)) {
                frame(events);
            }
            // So that the next click is not the third one.
            for _ in 0..20 {
                frame(Vec::new());
            }
        };
        frame(Vec::new());
        let folder = frame(Vec::new()).text("topics")?;
        double_click(&mut frame, folder);
        let file = frame(Vec::new()).text("port")?;
        double_click(&mut frame, file);
        let shown = frame(Vec::new());
        assert!(shown.says("Save Topics") && shown.says("You again"));

        // The topic itself is chosen at first, and its answers are below it.
        frame(press(Key::ArrowDown, Modifiers::NONE));
        frame(press(Key::Delete, Modifiers::NONE));
        assert!(
            !frame(Vec::new()).says("Halt!"),
            "the chosen answer is gone"
        );
        assert!(frame(Vec::new()).says("Unsaved"));
        frame(press(Key::Z, Modifiers::COMMAND));
        assert!(frame(Vec::new()).says("Halt!"));

        // The same keys in another tab leave the topics alone.
        let console = frame(Vec::new()).text("Console")?;
        for events in click(console) {
            frame(events);
        }
        frame(press(Key::Delete, Modifiers::NONE));
        assert!(frame(Vec::new()).says("Halt!"));
        Ok(())
    }
}
