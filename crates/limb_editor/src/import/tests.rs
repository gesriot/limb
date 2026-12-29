use std::collections::BTreeMap;

use egui::{Event, Modifiers, RawInput, Shape};
use glam::Vec3;
use limb_core::{Aabb, logging::LogBuffer};
use limb_scene::{PrefabAsset, SceneFile};

use super::{window::ImportEvent, *};
use crate::{
    scene_drop::{Dropped, drawn_bounds},
    state::{EditorState, Primitive},
    test_models::{box_glb, box_gltf, pack_glb},
    test_window::Window,
};

const SMALL: (Vec3, Vec3) = (Vec3::ZERO, Vec3::ONE);
const TALL: (Vec3, Vec3) = (Vec3::ZERO, Vec3::new(1.0, 5.0, 1.0));

/// A project and a folder outside it.
struct Fixture {
    project: tempfile::TempDir,
    outside: tempfile::TempDir,
    state: EditorState,
    dialog: ImportDialog,
    ctx: egui::Context,
    unsaved: Vec<String>,
}

impl Fixture {
    fn new() -> Result<Self> {
        let project = tempfile::tempdir()?;
        let state = EditorState::with_root(project.path(), LogBuffer::new(8))?;
        Ok(Self {
            project,
            outside: tempfile::tempdir()?,
            state,
            dialog: ImportDialog::default(),
            ctx: egui::Context::default(),
            unsaved: Vec::new(),
        })
    }

    /// Make a file outside the project.
    fn file(&self, name: &str, contents: impl AsRef<[u8]>) -> Result<PathBuf> {
        write(self.outside.path(), name, contents.as_ref())
    }

    /// Make a file of the project.
    fn asset(&self, name: &str, contents: impl AsRef<[u8]>) -> Result<PathBuf> {
        write(self.project.path(), name, contents.as_ref())
    }

    /// A `.gltf` with a buffer in a folder and a picture whose name needs an
    /// escape in the document.
    fn hero(&self, boxes: &[(Vec3, Vec3)]) -> Result<PathBuf> {
        let (text, buffer) = box_gltf(boxes, "data/hero.bin", &["textures/red%20cloth.png"]);
        self.file("data/hero.bin", buffer)?;
        self.file("textures/red cloth.png", picture()?)?;
        self.file("hero.gltf", text)
    }

    fn import(&mut self, folder: &str, files: &[&Path]) -> Option<ImportEvent> {
        self.drop_at(ImportPlace::Folder(folder.into()), files)
    }

    fn drop_at(&mut self, place: ImportPlace, files: &[&Path]) -> Option<ImportEvent> {
        let files: Vec<_> = files.iter().map(|file| file.to_path_buf()).collect();
        self.dialog
            .start(&files, place, &mut self.state, self.unsaved.clone())
    }

    /// The boxes around the objects at the top of the scene.
    fn boxes(&self) -> Result<Vec<Aabb>> {
        let state = &self.state;
        let mut scene = state.scene().clone_scene(&state.components)?;
        let roots: Vec<_> = scene.roots().to_vec();
        let mut boxes = Vec::new();
        for root in roots {
            let uuid = scene.uuid(root).context("a root has a UUID")?;
            boxes.extend(drawn_bounds(&mut scene, &state.assets, uuid)?);
        }
        Ok(boxes)
    }

    /// Draw the window. Returns its texts and what came of the event.
    fn frame(&mut self, events: Vec<Event>) -> (Vec<(String, egui::Pos2)>, Option<ImportEvent>) {
        let mut event = None;
        let mut first = true;
        let output = self.ctx.run_ui(
            RawInput {
                events,
                ..RawInput::default()
            },
            |ui| {
                let unsaved = self.unsaved.clone();
                let next = self.dialog.show(ui.ctx(), &mut self.state, |_| unsaved);
                if std::mem::take(&mut first) || next.is_some() {
                    event = next;
                }
            },
        );
        let mut texts = Vec::new();
        for clipped in &output.shapes {
            visit(&clipped.shape, &mut |shape| {
                if let Shape::Text(text) = shape {
                    texts.push((
                        text.galley.text().to_owned(),
                        text.visual_bounding_rect().center(),
                    ));
                }
            });
        }
        output.drop_without_applying_deltas();
        (texts, event)
    }

    fn says(&mut self, wanted: &str) -> bool {
        // A new window needs a frame to find its size.
        self.frame(vec![]);
        let (texts, _) = self.frame(vec![]);
        texts.iter().any(|(text, _)| text.contains(wanted))
    }

    fn click(&mut self, label: &str) -> Result<Option<ImportEvent>> {
        self.frame(vec![]);
        let (texts, _) = self.frame(vec![]);
        let pos = texts
            .iter()
            .find(|(text, _)| text == label)
            .map(|(_, pos)| *pos)
            .with_context(|| format!("no {label:?} among {texts:?}"))?;
        self.frame(vec![Event::PointerMoved(pos)]);
        let button = |pressed| Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        Ok(self.frame(vec![button(true), button(false)]).1)
    }

    fn key(&mut self, key: egui::Key) -> Option<ImportEvent> {
        self.frame(vec![]);
        self.frame(vec![]);
        let event = |pressed| Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        self.frame(vec![event(true), event(false)]).1
    }

    /// Every file and folder of the project with the contents of the files.
    fn tree(&self) -> Result<BTreeMap<String, Option<Vec<u8>>>> {
        let mut tree = BTreeMap::new();
        let root = self.project.path();
        let mut folders = vec![root.to_owned()];
        while let Some(folder) = folders.pop() {
            for entry in fs::read_dir(folder)? {
                let path = entry?.path();
                let name = path
                    .strip_prefix(root)?
                    .to_string_lossy()
                    .replace('\\', "/");
                if path.is_dir() {
                    tree.insert(name, None);
                    folders.push(path);
                } else {
                    tree.insert(name, Some(fs::read(&path)?));
                }
            }
        }
        Ok(tree)
    }

    fn files(&self) -> Result<Vec<String>> {
        let tree = self.tree()?;
        let files = tree.into_iter().filter(|(_, contents)| contents.is_some());
        Ok(files.map(|(name, _)| name).collect())
    }

    fn selected(&self) -> Option<String> {
        self.state.asset_browser.selected().map(ToString::to_string)
    }
}

fn write(root: &Path, name: &str, contents: &[u8]) -> Result<PathBuf> {
    let path = root.join(name);
    fs::create_dir_all(path.parent().context("a folder")?)?;
    fs::write(&path, contents)?;
    Ok(path)
}

fn visit(shape: &Shape, found: &mut dyn FnMut(&Shape)) {
    match shape {
        Shape::Vec(shapes) => shapes.iter().for_each(|shape| visit(shape, found)),
        shape => found(shape),
    }
}

fn picture() -> Result<Vec<u8>> {
    let mut bytes = std::io::Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(2, 2, image::Rgba([200, 30, 30, 255]))
        .write_to(&mut bytes, image::ImageFormat::Png)?;
    Ok(bytes.into_inner())
}

#[test]
fn a_model_brings_its_files_to_a_folder_of_its_own() -> Result<()> {
    let mut fixture = Fixture::new()?;
    let hero = fixture.hero(&[SMALL])?;
    fixture.file("hero.markers.ron", "(version: 1, clips: {})")?;
    // Chosen together with its own files, it is still one model.
    let buffer = fixture.outside.path().join("data/hero.bin");
    let cloth = fixture.outside.path().join("textures/red cloth.png");
    fixture.asset("models/old.glb", box_glb(&[SMALL]))?;
    let event = fixture.import("models", &[&hero, &buffer, &cloth]);
    assert!(event.context("no question")?.replaced.is_empty());
    assert_eq!(
        fixture.files()?,
        [
            "models/hero/data/hero.bin",
            "models/hero/hero.gltf",
            "models/hero/hero.markers.ron",
            "models/hero/textures/red cloth.png",
            "models/old.glb",
        ]
    );
    assert_eq!(fixture.selected().as_deref(), Some("models/hero/hero.gltf"));
    fixture
        .state
        .import_gltf(&"models/hero/hero.gltf".parse()?, None, None)?;

    // A .glb needs no folder, unless it has files beside it too.
    let single = fixture.file("one.glb", box_glb(&[SMALL]))?;
    let (text, buffer) = box_gltf(&[SMALL], "two.bin", &[]);
    fixture.file("two.bin", buffer)?;
    let split = fixture.file("two.glb", pack_glb(&text, &mut Vec::new()))?;
    fixture.import("models", &[&single, &split]);
    let files = fixture.files()?;
    for file in ["models/one.glb", "models/two/two.glb", "models/two/two.bin"] {
        assert!(files.iter().any(|known| known == file), "{file}: {files:?}");
    }
    Ok(())
}

#[test]
fn a_refused_file_leaves_nothing_in_the_project() -> Result<()> {
    let mut fixture = Fixture::new()?;
    fixture.asset("models/old.glb", box_glb(&[SMALL]))?;
    let before = fixture.tree()?;

    let no_picture = fixture.hero(&[SMALL])?;
    fs::remove_file(fixture.outside.path().join("textures/red cloth.png"))?;
    let (text, buffer) = box_gltf(&[SMALL], "../far.bin", &[]);
    fixture.file("far.bin", buffer)?;
    let leads_out = fixture.file("inner/far.gltf", text)?;
    let (text, buffer) = box_gltf(&[SMALL], "deep/../near.bin", &[]);
    fixture.file("near.bin", buffer)?;
    let winds = fixture.file("near.gltf", text)?;
    let (text, _) = box_gltf(&[SMALL], "https://example.com/a.bin", &[]);
    let remote = fixture.file("remote.gltf", text)?;
    let broken = fixture.file("broken.glb", "not a model")?;
    let sharp = fixture.file("a#b.wav", "")?;
    let hidden = fixture.file(".hidden.wav", "")?;
    let fbx = fixture.file("hero.fbx", "")?;
    let text = fixture.file("readme.txt", "entities: none")?;
    let markers = fixture.file("lost.markers.ron", "()")?;
    let item = fixture.file("big sword.item.ron", "()")?;
    let folder = fixture.outside.path().join("inner");
    let gone = fixture.outside.path().join("gone.wav");
    for (file, reason) in [
        (&no_picture, "red cloth.png is missing"),
        (&leads_out, "outside its own folder"),
        (&winds, "outside its own folder"),
        (&remote, "cannot be read"),
        (&broken, "cannot be read"),
        (&sharp, "cannot be the path of an asset"),
        (&hidden, "cannot be the path of an asset"),
        (&fbx, "Blender"),
        (&text, "Limb imports .glb"),
        (&markers, "comes along with its model"),
        (&folder, "folder is not imported"),
        (&gone, "cannot be read"),
        (&item, "ASCII letters"),
    ] {
        for to in ["", "models"] {
            assert!(fixture.import(to, &[file]).is_none(), "{file:?}");
            if fixture.dialog.is_open() && file == &item && to.is_empty() {
                fixture.key(egui::Key::Enter);
            }
            assert!(fixture.says(reason), "{file:?} must tell: {reason}");
            fixture.key(egui::Key::Escape);
            assert!(!fixture.dialog.is_open(), "{file:?}");
            assert_eq!(fixture.tree()?, before, "{file:?}");
        }
    }
    Ok(())
}

#[test]
fn the_asset_folder_itself_asks_where_the_files_go() -> Result<()> {
    let mut fixture = Fixture::new()?;
    let files = [
        fixture.file("one.glb", box_glb(&[SMALL]))?,
        fixture.file("door.luau", "return {}")?,
        fixture.file("door.props.ron", "()")?,
        fixture.file("bell.ogg", "")?,
        fixture.file("sky.HDR", "")?,
        fixture.file("wood.jpeg", "")?,
        fixture.file("lamp.prefab.ron", "()")?,
        fixture.file("talk.dialogue.ron", "()")?,
        fixture.file("gate.bp.ron", "()")?,
        fixture.file("day.schedule.ron", "()")?,
        fixture.file("coin.item.ron", "()")?,
        fixture.file("town.ron", "(version: 1, entities: [])")?,
    ];
    let mut chosen: Vec<_> = files.iter().map(PathBuf::as_path).collect();
    // It comes along with its script.
    chosen.remove(2);
    assert!(fixture.import("", &chosen).is_none());
    assert!(fixture.says("one.glb"));
    assert!(fixture.files()?.is_empty(), "nothing before the answer");
    fixture.key(egui::Key::Escape);
    assert!(!fixture.dialog.is_open());
    assert!(fixture.tree()?.is_empty(), "nothing after Cancel");

    fixture.import("", &chosen);
    fixture.key(egui::Key::Enter).context("imported")?;
    assert_eq!(
        fixture.files()?,
        [
            "audio/bell.ogg",
            "blueprints/gate.bp.ron",
            "dialogues/talk.dialogue.ron",
            "hdr/sky.HDR",
            "items/coin.item.ron",
            "models/one.glb",
            "prefabs/lamp.prefab.ron",
            "scenes/town.ron",
            "schedules/day.schedule.ron",
            "scripts/door.luau",
            "scripts/door.props.ron",
            "textures/wood.jpeg",
        ]
    );
    Ok(())
}

#[test]
fn a_new_folder_is_typed_and_made_with_the_first_file() -> Result<()> {
    let mut fixture = Fixture::new()?;
    let bell = fixture.file("bell.ogg", "")?;
    fixture.import("", &[&bell]);
    fixture.click("New Folder")?;
    fixture.frame(vec![]);
    fixture.frame(vec![Event::Text("bells/.old".into())]);
    assert!(fixture.says("cannot be empty, start with a dot"));
    fixture.key(egui::Key::Enter);
    assert!(fixture.tree()?.is_empty(), "a wrong folder name");
    for _ in 0..4 {
        fixture.key(egui::Key::Backspace);
    }
    fixture.frame(vec![Event::Text("big".into())]);
    fixture.key(egui::Key::Enter).context("imported")?;
    assert_eq!(fixture.files()?, ["audio/bells/big/bell.ogg"]);
    Ok(())
}

#[test]
fn keep_both_renames_the_whole_set_whatever_the_case() -> Result<()> {
    let mut fixture = Fixture::new()?;
    fixture.asset("models/Hero/old.txt", "an old folder")?;
    fixture.asset("scripts/Door.luau", "old")?;
    fixture.asset("scripts/door_2.props.ron", "somebody else's")?;
    let hero = fixture.hero(&[SMALL])?;
    fixture.file("hero.markers.ron", "(version: 1, clips: {})")?;
    let door = fixture.file("door.luau", "new")?;
    fixture.file("door.props.ron", "()")?;

    assert!(fixture.import("Scripts", &[&door]).is_none());
    assert!(fixture.says("scripts/Door.luau"));
    let before = fixture.tree()?;
    fixture.key(egui::Key::Escape);
    assert!(!fixture.dialog.is_open());
    assert_eq!(fixture.tree()?, before, "Cancel copies nothing");

    fixture.import("scripts", &[&door]);
    // Enter answers Keep Both.
    fixture.key(egui::Key::Enter).context("imported")?;
    fixture.import("models", &[&hero]);
    // Only a folder has the name: there is no file to replace.
    assert!(fixture.says("is something else"));
    fixture.click("Keep Both")?.context("imported")?;
    assert_eq!(
        fixture.files()?,
        [
            "models/Hero/old.txt",
            "models/hero_2/data/hero.bin",
            "models/hero_2/hero_2.gltf",
            "models/hero_2/hero_2.markers.ron",
            "models/hero_2/textures/red cloth.png",
            "scripts/Door.luau",
            "scripts/door_2.props.ron",
            "scripts/door_3.luau",
            "scripts/door_3.props.ron",
        ]
    );
    assert_eq!(
        fs::read_to_string(fixture.project.path().join("scripts/Door.luau"))?,
        "old"
    );
    assert_eq!(
        fixture.selected().as_deref(),
        Some("models/hero_2/hero_2.gltf")
    );
    Ok(())
}

#[test]
fn files_with_one_name_in_one_import_do_not_overwrite_each_other() -> Result<()> {
    let mut fixture = Fixture::new()?;
    let files = [
        fixture.file("a/bell.ogg", "a")?,
        fixture.file("b/Bell.ogg", "b")?,
        fixture.file("c/bell.ogg", "c")?,
    ];
    let files: Vec<_> = files.iter().map(PathBuf::as_path).collect();
    fixture.import("audio", &files);
    assert!(fixture.says("Another file of this import"));
    assert!(fixture.files()?.is_empty());
    fixture.click("Do the same with the other files")?;
    fixture.click("Keep Both")?.context("imported")?;
    assert_eq!(
        fixture.files()?,
        ["audio/Bell_2.ogg", "audio/bell.ogg", "audio/bell_3.ogg"]
    );
    Ok(())
}

/// The heights of the boxes that the open scene shows.
fn heights(fixture: &mut Fixture) -> Result<Vec<f32>> {
    let mut scene = fixture
        .state
        .scene()
        .clone_scene(&fixture.state.components)?;
    let roots: Vec<_> = scene
        .roots()
        .iter()
        .filter_map(|root| scene.uuid(*root))
        .collect();
    let mut heights = Vec::new();
    for root in roots {
        let bounds = drawn_bounds(&mut scene, &fixture.state.assets, root)?;
        heights.extend(bounds.map(|bounds| bounds.max().y - bounds.min().y));
    }
    Ok(heights)
}

#[test]
fn a_replaced_model_is_shown_at_once_and_the_edits_stay() -> Result<()> {
    let mut fixture = Fixture::new()?;
    fixture.asset("models/Hero.glb", box_glb(&[SMALL]))?;
    let address: AssetPath = "models/Hero.glb".parse()?;
    fixture.state.import_gltf(&address, None, None)?;
    let with_hero = fixture.state.scene_document()?;
    fixture.state.create_entity(None, Some(Primitive::Cube))?;
    let edited = fixture.state.scene_document()?;
    let revision = fixture.state.asset_cache_revision();
    assert_eq!(heights(&mut fixture)?, [1.0, 1.0]);

    let hero = fixture.file("hero.glb", box_glb(&[TALL]))?;
    fixture.import("models", &[&hero]);
    assert!(!fixture.says("not the same as before"));
    let event = fixture.click("Replace")?.context("replaced")?;
    assert_eq!(event.replaced, [address]);
    assert_eq!(fixture.files()?, ["models/Hero.glb"]);
    assert_eq!(heights(&mut fixture)?, [5.0, 1.0]);
    // The renderer must drop what it has of the old one.
    assert_ne!(fixture.state.asset_cache_revision(), revision);

    assert!(fixture.state.is_dirty());
    assert_eq!(fixture.state.scene_document()?, edited);
    fixture.state.undo_or_redo(false)?;
    assert_eq!(fixture.state.scene_document()?, with_hero);
    fixture.state.undo_or_redo(false)?;
    assert!(fixture.state.scene().roots().is_empty());
    fixture.state.undo_or_redo(true)?;
    assert_eq!(heights(&mut fixture)?, [5.0]);
    Ok(())
}

#[test]
fn a_new_file_under_the_name_of_a_deleted_one_is_the_one_that_shows() -> Result<()> {
    let mut fixture = Fixture::new()?;
    let old = fixture.asset("models/hero.glb", box_glb(&[SMALL]))?;
    let address: AssetPath = "models/hero.glb".parse()?;
    fixture.state.import_gltf(&address, None, None)?;
    let document = fixture.state.scene_document()?;
    fs::remove_file(old)?;
    let hero = fixture.file("hero.glb", box_glb(&[TALL]))?;
    fixture.import("models", &[&hero]).context("no question")?;
    assert_eq!(heights(&mut fixture)?, [5.0]);
    assert_eq!(fixture.state.scene_document()?, document);

    // An import that the scene does not use leaves the renderer alone.
    let revision = fixture.state.asset_cache_revision();
    let other = fixture.file("other.glb", box_glb(&[SMALL]))?;
    fixture.import("models", &[&other]).context("no question")?;
    assert_eq!(fixture.state.asset_cache_revision(), revision);
    Ok(())
}

#[test]
fn replacing_a_model_with_other_parts_warns_and_never_loses_a_used_one() -> Result<()> {
    let mut fixture = Fixture::new()?;
    fixture.asset("models/hero.glb", box_glb(&[SMALL, SMALL]))?;
    let more = fixture.file("more/hero.glb", box_glb(&[TALL, SMALL, SMALL]))?;
    let fewer = fixture.file("fewer/hero.glb", box_glb(&[TALL]))?;

    // Nobody uses it: fewer parts are only a reason to look.
    fixture.import("models", &[&fewer]);
    assert!(fixture.says("not the same as before"));
    fixture.key(egui::Key::Escape);

    let uses_second = |path: &str| {
        format!(
            r#"(version: 1, entities: [(uuid: "00000000-0000-4000-8000-000000000001",
                parent: None, components: {{
                    "MeshComponent": (mesh: "{path}#mesh1.0", material: "builtin://default_material")
                }})])"#
        )
    };
    for (file, text) in [
        ("scenes/town.ron", uses_second("models/hero.glb")),
        ("prefabs/lamp.prefab.ron", uses_second("Models/Hero.glb")),
        (
            "scripts/spawn.luau",
            r#"return { mesh = "models/hero.glb#mat1" }"#.to_owned(),
        ),
    ] {
        let path = fixture.asset(file, text)?;
        let before = fixture.tree()?;
        fixture.import("models", &[&fewer]);
        assert!(fixture.says(file), "{file} uses the second part");
        assert!(fixture.says("the new file has none"));
        // The button is off.
        assert!(fixture.click("Replace")?.is_none());
        assert_eq!(fixture.tree()?, before);
        fixture.key(egui::Key::Escape);
        fs::remove_file(path)?;
    }

    fixture
        .state
        .import_gltf(&"models/hero.glb".parse()?, None, None)?;
    let document = fixture.state.scene_document()?;
    fixture.import("models", &[&fewer]);
    assert!(fixture.says("the open scene uses"));
    fixture.key(egui::Key::Escape);

    fixture.import("models", &[&more]);
    assert!(fixture.says("not the same as before"));
    fixture.click("Replace")?.context("replaced")?;
    assert_eq!(fixture.state.scene_document()?, document);
    assert_eq!(heights(&mut fixture)?, [5.0]);
    Ok(())
}

#[test]
fn an_animated_model_keeps_the_skeleton_that_objects_name_by_number() -> Result<()> {
    let mut fixture = Fixture::new()?;
    let arm = crate::asset_browser::skinned_arm_fixture::skinned_arm_glb();
    fixture.asset("models/arm.glb", &arm)?;
    fixture
        .state
        .import_gltf(&"models/arm.glb".parse()?, None, None)?;
    let before = fixture.tree()?;
    let still = fixture.file("still/arm.glb", box_glb(&[SMALL]))?;
    fixture.import("models", &[&still]);
    assert!(fixture.says("the open scene uses"));
    assert!(fixture.click("Replace")?.is_none());
    fixture.key(egui::Key::Escape);
    assert_eq!(fixture.tree()?, before);

    let same = fixture.file("same/arm.glb", &arm)?;
    fixture.import("models", &[&same]);
    fixture.click("Replace")?.context("replaced")?;
    Ok(())
}

#[test]
fn an_open_scene_and_unsaved_files_are_not_replaced() -> Result<()> {
    let mut fixture = Fixture::new()?;
    let scene = "(version: 1, entities: [])";
    fixture.asset("scenes/town.ron", scene)?;
    fixture.asset("dialogues/talk.dialogue.ron", "old")?;
    fixture
        .state
        .load_scene("scenes/town.ron".parse()?, scene.parse_scene()?)?;
    fixture.unsaved = vec!["dialogues/talk.dialogue.ron".into()];
    let before = fixture.tree()?;
    let town = fixture.file("Town.ron", scene)?;
    let talk = fixture.file("talk.dialogue.ron", "new")?;
    for (folder, file, reason) in [
        ("scenes", &town, "is open in Viewport"),
        ("dialogues", &talk, "unsaved changes"),
    ] {
        fixture.import(folder, &[file]);
        assert!(fixture.says(reason));
        assert!(fixture.click("Replace")?.is_none());
        fixture.key(egui::Key::Escape);
        assert_eq!(fixture.tree()?, before);
    }
    fixture.unsaved.clear();
    fixture.import("dialogues", &[&talk]);
    let event = fixture.click("Replace")?.context("replaced")?;
    assert_eq!(event.replaced.len(), 1);
    Ok(())
}

trait ParseScene {
    fn parse_scene(&self) -> Result<SceneFile>;
}

impl ParseScene for str {
    fn parse_scene(&self) -> Result<SceneFile> {
        Ok(ron::from_str(self)?)
    }
}

#[test]
fn a_file_of_the_project_is_selected_and_not_copied() -> Result<()> {
    let mut fixture = Fixture::new()?;
    let bell = fixture.asset("audio/deep/bell.ogg", "")?;
    let before = fixture.tree()?;
    for folder in ["", "models"] {
        fixture.state.asset_browser.reveal("other.ogg".parse()?);
        fixture.import(folder, &[&bell]).context("no question")?;
        assert_eq!(fixture.selected().as_deref(), Some("audio/deep/bell.ogg"));
        assert_eq!(fixture.tree()?, before);
    }
    Ok(())
}

#[test]
fn a_failure_in_the_middle_takes_back_every_file_and_folder() -> Result<()> {
    let mut fixture = Fixture::new()?;
    fixture.asset("audio/bell.ogg", "old")?;
    let bell = fixture.file("bell.ogg", "new")?;
    let hero = fixture.hero(&[SMALL])?;
    let before = fixture.tree()?;
    fixture.import("audio", &[&bell, &hero]);
    // The model was read already; its picture goes away before the copying.
    fs::remove_file(fixture.outside.path().join("textures/red cloth.png"))?;
    assert!(fixture.click("Replace")?.is_none());
    assert!(fixture.says("Nothing was imported"));
    assert!(fixture.says("red cloth.png"));
    assert_eq!(fixture.tree()?, before);
    fixture.click("Close")?;
    assert!(!fixture.dialog.is_open());
    Ok(())
}

#[cfg(windows)]
#[test]
fn the_download_mark_of_a_file_stays_outside() -> Result<()> {
    let mut fixture = Fixture::new()?;
    let hero = fixture.hero(&[SMALL])?;
    let mark = |file: &Path| PathBuf::from(format!("{}:Zone.Identifier", file.display()));
    let picture = fixture.outside.path().join("textures/red cloth.png");
    for file in [&hero, &picture] {
        fs::write(mark(file), "[ZoneTransfer]\r\nZoneId=3\r\n")?;
        assert!(fs::read(mark(file)).is_ok());
    }
    fixture.import("models", &[&hero]).context("imported")?;
    for file in fixture.files()? {
        assert!(
            fs::read(mark(&fixture.project.path().join(&file))).is_err(),
            "{file}"
        );
    }
    Ok(())
}

#[test]
fn files_dropped_on_asset_browser_go_to_the_folder_under_them() -> Result<()> {
    let mut fixture = Fixture::new()?;
    fs::create_dir_all(fixture.project.path().join("audio/bells"))?;
    fixture
        .state
        .asset_browser
        .reveal("audio/none.ogg".parse()?);
    let files = [fixture.file("one.ogg", "1")?, fixture.file("two.wav", "2")?];
    let state = &mut fixture.state;
    let mut window = Window::new();
    // Another program has the focus while its files are dragged.
    window.focused = false;
    window.frame(state, vec![]);
    let picture = window.frame(state, vec![]);
    let folder = picture.text("bells")?;
    let (held, dropped) = window.drop_files(state, &files, folder);
    assert!(held.framed_at(folder));
    assert!(!dropped.framed_at(folder), "the frame goes with the files");
    let root = fixture.project.path();
    let names = |folder: &str| -> Result<Vec<String>> {
        let mut names = Vec::new();
        for entry in fs::read_dir(root.join(folder))? {
            names.push(entry?.file_name().to_string_lossy().into_owned());
        }
        names.sort();
        Ok(names)
    };
    assert_eq!(names("audio/bells")?, ["one.ogg", "two.wav"]);

    // The rest of the panel is the open folder.
    state.asset_browser.reveal("audio/none.ogg".parse()?);
    let picture = window.frame(state, vec![]);
    let free = picture.text("bells")? + egui::vec2(300.0, 0.0);
    let (held, _) = window.drop_files(state, &files[..1], free);
    assert!(held.framed_at(free));
    assert_eq!(names("audio")?, ["bells", "one.ogg"]);

    // Files of other kinds are explained, and their place is not framed.
    let sketch = write(fixture.outside.path(), "hero.fbx", b"")?;
    let (held, dropped) = window.drop_files(state, &[sketch], free);
    assert!(!held.framed_at(free));
    assert!(dropped.says("Blender"));
    // An open window takes no files.
    let (held, dropped) = window.drop_files(state, &files[1..], free);
    assert!(held.says("Close the open window first"));
    assert!(dropped.says("Blender"));
    assert_eq!(names("audio")?, ["bells", "one.ogg"]);
    window.key(state, egui::Key::Escape);

    state.play()?;
    let (held, dropped) = window.drop_files(state, &files[1..], free);
    assert!(!held.framed_at(free));
    assert!(held.says("Stop the game first"));
    assert!(!dropped.says("Stop the game first"));
    assert_eq!(names("audio")?, ["bells", "one.ogg"]);
    Ok(())
}

const POINT: Vec3 = Vec3::new(3.0, 2.0, -4.0);

/// A prefab with one cube of a metre, its origin in the middle.
fn lamp() -> Result<String> {
    let folder = tempfile::tempdir()?;
    let mut state = EditorState::with_root(folder.path(), LogBuffer::new(8))?;
    state.create_entity(None, Some(Primitive::Cube))?;
    let prefab = PrefabAsset::try_from_scene_file(state.scene_document()?)?;
    Ok(prefab.to_ron()?)
}

#[test]
fn a_model_dropped_on_viewport_is_copied_and_stands_on_the_point() -> Result<()> {
    let mut fixture = Fixture::new()?;
    let hero = fixture.hero(&[TALL])?;
    let empty = fixture.state.scene_document()?;
    assert!(
        fixture
            .drop_at(ImportPlace::Viewport(POINT), &[&hero])
            .is_none()
    );
    assert!(fixture.says("Add to Scene"));
    assert!(fixture.tree()?.is_empty(), "nothing before the answer");
    fixture.key(egui::Key::Enter).context("imported")?;
    let boxes = fixture.boxes()?;
    assert_eq!(boxes.len(), 1);
    let foot = boxes[0].center().with_y(boxes[0].min().y);
    assert!(foot.abs_diff_eq(POINT, 1e-4), "{foot}");
    let files = fixture.files()?;
    assert_eq!(files.len(), 3);
    assert_eq!(fixture.selected().as_deref(), Some("models/hero/hero.gltf"));

    // Undo is about the scene. The files stay.
    fixture.state.undo_or_redo(false)?;
    assert_eq!(fixture.state.scene_document()?, empty);
    assert!(!fixture.state.history_available().0);
    assert_eq!(fixture.files()?, files);

    // Without the mark the model is only copied. Esc copies nothing.
    let other = fixture.file("other.glb", box_glb(&[SMALL]))?;
    fixture.drop_at(ImportPlace::Viewport(POINT), &[&other]);
    fixture.key(egui::Key::Escape);
    assert!(!fixture.dialog.is_open());
    assert_eq!(fixture.files()?, files);
    fixture.drop_at(ImportPlace::Viewport(POINT), &[&other]);
    fixture.click("Add to Scene")?;
    fixture.key(egui::Key::Enter).context("imported")?;
    assert_eq!(fixture.state.scene_document()?, empty);
    assert_eq!(fixture.files()?.len(), 4);

    // It is in the project now, so it is added without another copy.
    let inside = fixture.project.path().join("models/other.glb");
    fixture.drop_at(ImportPlace::Viewport(POINT), &[&inside]);
    assert!(fixture.says("models/other.glb is in the project already."));
    fixture.key(egui::Key::Enter).context("added")?;
    assert_eq!(fixture.boxes()?.len(), 1);
    assert_eq!(fixture.files()?.len(), 4);
    Ok(())
}

#[test]
fn several_objects_stand_in_a_row_and_go_with_one_undo() -> Result<()> {
    let mut fixture = Fixture::new()?;
    let wide = (Vec3::new(-4.0, 0.0, 0.0), Vec3::new(3.0, 1.0, 1.0));
    let files = [
        fixture.file("wide.glb", box_glb(&[wide]))?,
        fixture.file("small.glb", box_glb(&[SMALL]))?,
        fixture.file("lamp.prefab.ron", lamp()?)?,
        fixture.file("tall.glb", box_glb(&[TALL]))?,
    ];
    let files: Vec<_> = files.iter().map(PathBuf::as_path).collect();
    for place in [ImportPlace::Viewport(POINT), ImportPlace::Hierarchy(None)] {
        let on_point = matches!(place, ImportPlace::Viewport(_));
        fixture.drop_at(place, &files);
        fixture.key(egui::Key::Enter);
        // The second time every name is taken.
        if fixture.dialog.is_open() {
            fixture.click("Do the same with the other files")?;
            fixture.click("Keep Both")?.context("imported")?;
        }
        let mut boxes = fixture.boxes()?;
        assert_eq!(boxes.len(), 4);
        assert_eq!(fixture.state.selection_ids().count(), 4);
        boxes.sort_by(|a, b| a.min().x.total_cmp(&b.min().x));
        for pair in boxes.windows(2) {
            assert!(pair[0].max().x < pair[1].min().x, "{pair:?}");
        }
        if on_point {
            let foot = boxes[0].center().with_y(boxes[0].min().y);
            assert!(foot.abs_diff_eq(POINT, 1e-4), "{foot}");
        }
        fixture.state.undo_or_redo(false)?;
        assert!(fixture.state.scene().roots().is_empty());
        assert!(!fixture.state.history_available().0);
    }
    assert_eq!(fixture.files()?.len(), 8);
    Ok(())
}

#[test]
fn files_dropped_on_a_row_belong_to_its_object() -> Result<()> {
    let mut fixture = Fixture::new()?;
    fixture.state.create_entity(None, None)?;
    let row = fixture.state.selected.context("the row")?;
    let hero = fixture.file("hero.glb", box_glb(&[SMALL]))?;
    let door = fixture.file("door.luau", "return {}")?;
    let gate = fixture.file("gate.luau", "return {}")?;
    let bare = fixture.state.scene_document()?;

    // The model and the script come and go together.
    fixture.drop_at(ImportPlace::Hierarchy(Some(row)), &[&hero, &door]);
    assert!(fixture.says("under Entity"));
    assert!(fixture.says("Attach to Entity"));
    fixture.key(egui::Key::Enter).context("imported")?;
    let entity = fixture.state.resolve(row)?;
    let children = fixture.state.scene().children(entity);
    assert_eq!(children.map(|children| children.0.len()), Some(1));
    assert_eq!(fixture.state.script_of(row)?, "scripts/door.luau");
    let with_door = fixture.state.scene_document()?;
    fixture.state.undo_or_redo(false)?;
    assert_eq!(fixture.state.scene_document()?, bare);
    fixture.state.undo_or_redo(true)?;
    assert_eq!(fixture.state.scene_document()?, with_door);

    // Another script asks first. Cancel is the answer of Enter, and nothing
    // is copied by it.
    let files = fixture.tree()?;
    fixture.drop_at(ImportPlace::Hierarchy(Some(row)), &[&gate]);
    fixture.key(egui::Key::Enter);
    assert!(fixture.says("Replace the script?"));
    fixture.key(egui::Key::Enter);
    assert!(fixture.says("Attach to Entity"));
    assert_eq!(fixture.tree()?, files);
    fixture.click("Attach to Entity")?;
    fixture.key(egui::Key::Enter);
    fixture.click("Replace")?.context("imported")?;
    assert_eq!(fixture.state.script_of(row)?, "scripts/gate.luau");
    fixture.state.undo_or_redo(false)?;
    assert_eq!(fixture.state.scene_document()?, with_door);

    // The script that it has already keeps its properties.
    let same = fixture.project.path().join("scripts/door.luau");
    fixture.drop_at(ImportPlace::Hierarchy(Some(row)), &[&same]);
    fixture.key(egui::Key::Enter).context("nothing to do")?;
    assert_eq!(fixture.state.scene_document()?, with_door);
    assert_eq!(fixture.state.history_available(), (true, true));

    // Two scripts are too many for one object, and Viewport has no row.
    let one = fixture.file("one.luau", "")?;
    let two = fixture.file("two.luau", "")?;
    fixture.drop_at(ImportPlace::Hierarchy(Some(row)), &[&one, &two]);
    assert!(!fixture.says("Attach to"));
    fixture.key(egui::Key::Escape);
    fixture.drop_at(ImportPlace::Viewport(POINT), &[&one]);
    assert!(!fixture.says("Attach to"));
    assert!(!fixture.says("Add to Scene"));
    fixture.key(egui::Key::Enter).context("imported")?;
    assert_eq!(fixture.state.scene_document()?, with_door);
    Ok(())
}

#[test]
fn the_last_folder_of_each_kind_is_offered_again() -> Result<()> {
    let mut fixture = Fixture::new()?;
    let hero = fixture.file("hero.glb", box_glb(&[SMALL]))?;
    let bell = fixture.file("bell.ogg", "")?;
    fixture
        .import("people/town", &[&hero])
        .context("no question")?;
    let next = fixture.file("next.glb", box_glb(&[SMALL]))?;
    fixture.drop_at(ImportPlace::Hierarchy(None), &[&next, &bell]);
    assert!(fixture.says("people/town"));
    fixture.key(egui::Key::Enter).context("imported")?;
    assert_eq!(
        fixture.files()?,
        [
            "audio/bell.ogg",
            "people/town/hero.glb",
            "people/town/next.glb"
        ]
    );
    Ok(())
}

#[test]
fn an_open_prefab_takes_models_under_its_root_and_only_copies_prefabs() -> Result<()> {
    let mut fixture = Fixture::new()?;
    let lamp = lamp()?;
    let file = lamp.parse_scene()?;
    fixture.state.load_scene("post.prefab.ron".parse()?, file)?;
    let before = fixture.state.scene_document()?;
    let hero = fixture.file("hero.glb", box_glb(&[TALL]))?;
    let other = fixture.file("lamp.prefab.ron", lamp)?;
    fixture.drop_at(ImportPlace::Viewport(POINT), &[&hero, &other]);
    assert!(fixture.says("It is only copied."));
    fixture.key(egui::Key::Enter).context("imported")?;
    let scene = fixture.state.scene();
    let [root] = scene.roots() else {
        panic!("a prefab has one root");
    };
    assert_eq!(scene.children(*root).map(|all| all.0.len()), Some(1));
    PrefabAsset::try_from_scene_file(fixture.state.scene_document()?)?;
    fixture.state.undo_or_redo(false)?;
    assert_eq!(fixture.state.scene_document()?, before);
    assert_eq!(
        fixture.files()?,
        ["models/hero.glb", "prefabs/lamp.prefab.ron"]
    );
    Ok(())
}

#[test]
fn files_that_cannot_be_added_do_not_stay_in_the_project() -> Result<()> {
    let mut fixture = Fixture::new()?;
    fixture.asset("models/hero.glb", box_glb(&[SMALL]))?;
    let address: AssetPath = "models/hero.glb".parse()?;
    fixture.state.import_gltf(&address, None, None)?;
    let scene = fixture.state.scene_document()?;
    let files = fixture.tree()?;
    let hero = fixture.file("hero.glb", box_glb(&[TALL]))?;
    let broken = fixture.file("lamp.prefab.ron", "(version: 1, entities: [])")?;
    fixture.drop_at(ImportPlace::Viewport(POINT), &[&hero, &broken]);
    fixture.key(egui::Key::Enter);
    assert!(fixture.click("Replace")?.is_none());
    assert!(fixture.says("Nothing was imported"));
    assert!(fixture.says("lamp.prefab.ron"));
    assert_eq!(fixture.tree()?, files);
    // The scene is back to the model that is on the disk again.
    assert_eq!(fixture.state.scene_document()?, scene);
    assert_eq!(heights(&mut fixture)?, [1.0]);
    fixture.key(egui::Key::Escape);

    // The next import under a name that failed shows its own contents.
    let nobody = fixture.file("a/new.glb", box_glb(&[SMALL]))?;
    fixture.drop_at(ImportPlace::Viewport(POINT), &[&nobody, &broken]);
    fixture.key(egui::Key::Enter);
    assert!(fixture.says("Nothing was imported"));
    fixture.key(egui::Key::Escape);
    assert_eq!(fixture.tree()?, files);
    let new = fixture.file("b/new.glb", box_glb(&[TALL]))?;
    fixture.drop_at(ImportPlace::Viewport(POINT), &[&new]);
    fixture.key(egui::Key::Enter).context("imported")?;
    assert_eq!(heights(&mut fixture)?, [1.0, 5.0]);
    Ok(())
}

#[test]
fn files_dropped_on_the_scene_open_one_window_without_the_focus() -> Result<()> {
    let mut fixture = Fixture::new()?;
    fixture.state.create_entity(None, None)?;
    let row_uuid = fixture.state.selected.context("the row")?;
    fixture.state.rename_entity(row_uuid, "Gatekeeper".into())?;
    // Then Inspector does not repeat the name.
    fixture.state.select_from_viewport(None)?;
    let hero = fixture.file("hero.glb", box_glb(&[SMALL]))?;
    let bell = fixture.file("bell.ogg", "")?;
    let sketch = fixture.file("hero.fbx", "")?;
    let folder = fixture.outside.path().to_owned();
    let before = fixture.tree()?;
    let state = &mut fixture.state;
    let mut window = Window::new();
    window.focused = false;
    window.frame(state, vec![]);
    let picture = window.frame(state, vec![]);
    let (viewport, row) = (picture.viewport()?, picture.text("Gatekeeper")?);

    let (held, _) = window.drop_files(state, &[hero.clone(), bell], viewport);
    assert!(held.framed_at(viewport));
    let (dropped, place) = window.dock.take_viewport_drop().context("the drop")?;
    assert!(
        (place - glam::Vec2::new(0.5, 0.6)).length() < 0.05,
        "{place}"
    );
    let Dropped::Files(files) = dropped else {
        panic!("files from outside");
    };
    assert_eq!(files.len(), 2);
    window.dock.import_at(files, POINT);
    for _ in 0..3 {
        window.frame(state, vec![]);
    }
    let picture = window.frame(state, vec![]);
    assert!(picture.says("Add to Scene") && picture.says("bell.ogg"));
    window.key(state, egui::Key::Escape);

    let (held, dropped) = window.drop_files(state, std::slice::from_ref(&hero), row);
    assert!(held.framed_at(row));
    assert!(!held.framed_at(viewport));
    assert!(dropped.says("under Gatekeeper"));
    window.key(state, egui::Key::Escape);

    // A place is not framed for what cannot be imported, but the window says
    // what to do about it.
    for (file, reason) in [(sketch, "Blender"), (folder, "a folder")] {
        let (held, dropped) = window.drop_files(state, &[file], row);
        assert!(!held.framed_at(row), "{reason}");
        assert!(dropped.says(reason), "{reason}");
        window.key(state, egui::Key::Escape);
    }

    state.play()?;
    window.frame(state, vec![]);
    for place in [viewport, row] {
        let (held, dropped) = window.drop_files(state, std::slice::from_ref(&hero), place);
        assert!(!held.framed_at(place));
        assert!(held.says("Stop the game first"));
        assert!(!dropped.says("Add to Scene"));
        assert!(window.dock.take_viewport_drop().is_none());
    }
    state.stop();
    assert!(state.resolve(row_uuid).is_ok());
    assert_eq!(fixture.tree()?, before);
    Ok(())
}
