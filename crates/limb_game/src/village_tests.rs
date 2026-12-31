//! Exercise the published project with the same interaction and UI events as a host.
use std::{
    f32::consts::TAU,
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{Context, Result};
use glam::{EulerRot, Vec2, Vec3};
use limb_assets::AssetServer;
use limb_core::{ButtonBinding, InputState, Key};
use limb_gameplay::{Fact, JournalContent, JournalStatus, SlotStore};
use limb_project::{PlayerSettings, Project};
use limb_scene::{
    BoneAttachment, ComponentRegistry, DeserializeContext, Entity, Inventory, Scene, SceneFile,
    Tag, Transform,
};
use limb_ui::{EquipmentOrigin, ItemTransfer, UiEvent, Widget};

use crate::Simulation;

mod combat;
#[path = "../examples/support/village.rs"]
mod village;

const TICK: Duration = Duration::from_nanos(16_666_667);
const NOTE: &str = "Верстак слева от мешков.\nBring the weight back to Elin.";

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/village")
}

#[test]
fn village_project_is_independent_and_matches_generator() -> Result<()> {
    // Match the exporters' and the --check entry point's project validators.
    let project = Project::open(root())?;
    assert_eq!(project.id(), "village");
    let report = limb_localization::validate_project_ui(
        project.root(),
        project.languages(),
        project.default_language(),
    );
    assert!(report.is_ok(), "{:#?}", report.diagnostics());
    let dialogue = crate::validate_dialogue_project(&project);
    let navigation = crate::validate_navigation_project(&project);
    let terrain = crate::validate_terrain_project(&project);
    let items = crate::validate_item_project(&project);
    assert!(dialogue.is_empty(), "{dialogue:#?}");
    assert!(navigation.is_empty(), "{navigation:#?}");
    assert!(terrain.is_empty(), "{terrain:#?}");
    assert!(items.is_empty(), "{items:#?}");
    for (path, scene) in village::build(project.assets_root())? {
        assert_eq!(
            scene.to_ron()?.as_bytes(),
            fs::read(project.assets_root().join(path))?,
            "regenerate {path} with write_village",
        );
    }
    Ok(())
}

#[test]
fn village_player_who_walks_off_the_map_comes_back_and_so_does_an_older_slot() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let project = Project::open(root())?;
    let store = SlotStore::new(temp.path().into(), project.id().into());
    let mut run = Run::open(&project, store)?;
    // The camera looks along -Z: W leads over the northern edge.
    let ground = run
        .assets
        .terrain(&"terrains/alderbrook.terrain.ron".parse()?)
        .and_then(|terrain| terrain.height_at(0.0, -118.0))
        .context("ground near the edge")?;
    run.place_player(Vec3::new(0.0, ground + 0.95, -118.0))?;
    run.input.press(Key::W);
    let mut lowest = f32::MAX;
    for _ in 0..60 * 12 {
        run.tick()?;
        lowest = lowest.min(run.position("Player")?.y);
    }
    run.input.release(Key::W);
    assert!(lowest < ground - 5.0, "the player must have left the map");
    for _ in 0..60 * 4 {
        run.tick()?;
    }
    let back = run.position("Player")?.y;
    assert!(back > ground - 5.0, "still falling at {back}");
    run.tap(Key::F5)?;

    // A slot that an earlier version saved during the fall.
    run.place_player(Vec3::new(0.9, -34_878.0, 146.0))?;
    run.tap(Key::F5)?;
    run.tap(Key::F9)?;
    for _ in 0..60 {
        run.tick()?;
    }
    let back = run.position("Player")?.y;
    assert!(back > -5.0, "still falling at {back}");
    Ok(())
}

#[test]
fn village_roofs_do_not_come_between_the_camera_and_the_player() -> Result<()> {
    let slots = tempfile::tempdir()?;
    let project = Project::open(root())?;
    let store = SlotStore::new(slots.path().into(), project.id().into());
    let mut run = Run::open(&project, store)?;
    let roofs: Vec<Transform> = run
        .scene()
        .roots()
        .iter()
        .filter(|&&entity| {
            run.scene()
                .component::<Tag>(entity)
                .is_some_and(|tag| tag.0 == "Pitched roof")
        })
        .filter_map(|&entity| run.scene().component::<Transform>(entity).map(|pose| *pose))
        .collect();
    assert_eq!(roofs.len(), 8);
    // On the well, and on the ground beside the walls and under the eaves.
    for place in [
        Vec3::new(-4.18, 1.52, -0.42),
        Vec3::new(-4.0, 0.91, 3.4),
        Vec3::new(-6.2, 0.91, 1.3),
        Vec3::new(-2.9, 0.91, -3.4),
        Vec3::new(2.85, 0.91, -5.0),
        Vec3::new(4.9, 0.91, -3.4),
    ] {
        run.place_player(place)?;
        for _ in 0..24 {
            // An even turn; the camera needs no time to come closer.
            run.input
                .add_mouse_delta(Vec2::new(TAU / 24.0 / (0.002 * 0.125), 0.0));
            run.tick()?;
            let camera = run.position("Chase camera")?;
            let player = run.position("Player")?;
            for roof in &roofs {
                let local = |point: Vec3| roof.rotation.inverse() * (point - roof.position);
                let (from, to) = (local(player), local(camera));
                let half: Vec3 = 0.5 * roof.scale;
                let mut inside = (0.0_f32, 1.0_f32);
                for axis in 0..3 {
                    let step = to[axis] - from[axis];
                    let ends = [
                        (-half[axis] - from[axis]) / step,
                        (half[axis] - from[axis]) / step,
                    ];
                    inside.0 = inside.0.max(ends[0].min(ends[1]));
                    inside.1 = inside.1.min(ends[0].max(ends[1]));
                }
                assert!(
                    inside.0 > inside.1,
                    "a roof hides the player at {place} from {camera}"
                );
            }
        }
    }
    Ok(())
}

#[test]
fn village_pauses_when_the_player_leaves_and_names_a_key_with_two_actions() -> Result<()> {
    let slots = tempfile::tempdir()?;
    let project = Project::open(root())?;
    let store = SlotStore::new(slots.path().join("slots"), project.id().into());
    let mut run = Run::open(&project, store)?;
    let file = slots.path().join("settings.ron");
    let mut settings = PlayerSettings::load_at(&project, file.clone());
    settings.set_axis_sensitivity("look_x", 0.0031)?;
    std::fs::remove_file(&file)?;
    run.sim.presentation_mut().set_player_settings(settings);
    let warned = |run: &Run| {
        run.sim.presentation().model.panels().iter().any(|panel| {
            panel.widgets().iter().any(
                |widget| matches!(widget, Widget::Text(text) if text.contains("Several actions share")),
            )
        })
    };

    run.sim.presentation_mut().focus_lost = true;
    run.tick()?;
    assert!(run.sim.presentation().paused && !warned(&run));
    run.tick()?;
    run.tick()?;
    assert!(!file.exists(), "a menu without an edit saves nothing");
    // The rows keep their places, and the news is said where the player clicked.
    let rows = |run: &Run| -> Vec<String> {
        let panels = run.sim.presentation().model.panels();
        let widgets = panels.iter().flat_map(|panel| panel.widgets());
        let row = |widget: &Widget| match widget {
            Widget::Button { id, .. } => id.clone(),
            Widget::Text(text) => text.clone(),
            _ => String::new(),
        };
        widgets.map(row).collect()
    };
    let before = rows(&run);
    let jump = before.iter().position(|row| row == "bind_jump");
    let jump = jump.context("the row of the jump")?;
    run.click("keys", "bind_jump")?;
    run.tick()?;
    let waiting = rows(&run);
    assert_eq!(waiting[jump], "waiting_jump");
    assert_eq!(waiting[jump + 1], "waiting_interact");
    assert_eq!(waiting.len(), before.len());
    assert!(run.sim.capture_player_binding(ButtonBinding::Key(Key::E)));
    run.tick()?;
    assert!(warned(&run), "E is the key of two actions");
    let shared = "Several actions share E.";
    assert_eq!(
        rows(&run)[jump..jump + 4],
        ["bind_jump", shared, "bind_interact", shared]
    );
    run.click("keys", "reset")?;
    assert!(!warned(&run));
    run.click("pause", "continue")?;
    assert!(!run.sim.presentation().paused);

    // The conversation waits behind the menu.
    run.use_target("Elin", 1.05)?;
    run.sim.presentation_mut().focus_lost = true;
    run.tick()?;
    assert!(run.sim.presentation().paused);
    run.click("pause", "continue")?;
    assert!(run.sim.dialogue().is_some() && !run.sim.presentation().paused);
    Ok(())
}

/// The texts of the interface and the height of each on a screen.
fn texts_on_screen(run: &Run, host: &mut limb_ui_egui::UiHost) -> Vec<(String, f32)> {
    let size = egui::vec2(1280.0, 720.0);
    let mut shapes = Vec::new();
    // The panel scrolls to its end, and the layout comes to rest.
    for frame in 0..20 {
        let mut input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
            ..Default::default()
        };
        input
            .events
            .push(egui::Event::PointerMoved((size / 2.0).to_pos2()));
        if frame < 9 {
            input.events.push(egui::Event::MouseWheel {
                phase: egui::TouchPhase::Move,
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, -600.0),
                modifiers: egui::Modifiers::NONE,
            });
        }
        let model = &run.sim.presentation().model;
        let mut output = host.run(input, model, 1.0, true).output;
        output.textures_delta.clear();
        shapes = output.shapes;
    }
    shapes
        .iter()
        .filter_map(|clipped| match &clipped.shape {
            // The field for a name is empty.
            egui::Shape::Text(text) if !text.galley.text().is_empty() => Some((
                text.galley.text().to_owned(),
                text.visual_bounding_rect().center().y,
            )),
            _ => None,
        })
        .collect()
}

#[test]
fn village_menu_rows_stay_in_place_while_one_waits_for_a_key() -> Result<()> {
    for (language, row, prompt) in [
        ("en", "Rebind ", "Press a key"),
        ("ru", "Назначить ", "Клавиша или кнопка"),
    ] {
        let project = Project::open(root())?;
        let slots = tempfile::tempdir()?;
        let store = SlotStore::new(slots.path().into(), project.id().into());
        let mut run = Run::open(&project, store)?;
        let mut settings = PlayerSettings::load_at(&project, slots.path().join("settings.ron"));
        settings.set_language(language)?;
        run.sim.presentation_mut().set_player_settings(settings);
        run.tap(Key::Escape)?;
        let mut host = limb_ui_egui::UiHost::new(project.assets_root());
        let (theme, fonts, _) = limb_localization::load_theme(project.root());
        host.configure(&theme, &fonts);

        // R heals too, so there is a warning below both rows.
        run.click("keys", "bind_fire")?;
        assert!(run.sim.capture_player_binding(ButtonBinding::Key(Key::R)));
        run.tick()?;
        let before = texts_on_screen(&run, &mut host);
        run.click("keys", "bind_fire")?;
        run.tick()?;
        let waiting = texts_on_screen(&run, &mut host);
        assert_eq!(before.len(), waiting.len());
        let mut prompts = 0;
        for ((text, y), (text_waiting, y_waiting)) in before.iter().zip(&waiting) {
            assert!((y - y_waiting).abs() < 1.5, "{text}: {y}, {y_waiting}");
            if text != text_waiting {
                assert!(text.starts_with(row) && text_waiting.starts_with(prompt));
                prompts += 1;
            }
        }
        assert_eq!(prompts, 1);
    }
    Ok(())
}

#[test]
fn village_terrain_is_flat_at_the_goals_of_residents() -> Result<()> {
    let project = Project::open(root())?;
    let mut assets = AssetServer::with_root(project.assets_root())?;
    let scene = SceneFile::read(&assets.root().join(village::STREET))?.into_scene(
        &mut DeserializeContext::new(&mut assets),
        &ComponentRegistry::new(),
    )?;
    let terrain = assets
        .terrain(&"terrains/alderbrook.terrain.ron".parse()?)
        .context("Alderbrook terrain must be loaded with the street")?;
    assert_eq!(terrain.info.size, 513);
    assert!((terrain.info.step - 0.5).abs() < f32::EPSILON);
    assert_eq!(terrain.info.layers.len(), 4);
    scene.visit_waypoints(|_, _, waypoint, position| {
        let height = terrain.height_at(position.x, position.z);
        assert!(
            height.is_some_and(|height| height.abs() < 1e-4),
            "{}: {position}",
            waypoint.name
        );
    });
    assert!(terrain.height_at(7.6, 8.0).context("brook bed")? < -0.75);
    assert!(terrain.height_at(-32.0, -25.0).context("western hill")? > 6.0);
    Ok(())
}

struct Run {
    sim: Simulation,
    assets: AssetServer,
    input: InputState<Key>,
}

impl Run {
    fn open(project: &Project, store: SlotStore) -> Result<Self> {
        let mut assets = AssetServer::with_root(project.assets_root())?;
        let path = project.startup_scene().clone();
        let scene = SceneFile::read(&assets.root().join(path.to_string()))?.into_scene(
            &mut DeserializeContext::new(&mut assets),
            &ComponentRegistry::new(),
        )?;
        let mut sim = Simulation::for_project_with_slots(scene, project, Some(path), store);
        sim.require_runtime_camera();
        let mut run = Self {
            sim,
            assets,
            input: InputState::default(),
        };
        run.tick()?;
        Ok(run)
    }

    fn tick(&mut self) -> Result<()> {
        self.sim
            .tick_project_with_input(TICK, &mut self.assets, &mut self.input)?;
        Ok(())
    }

    fn tap(&mut self, key: Key) -> Result<()> {
        self.input.press(key);
        self.tick()?;
        self.input.release(key);
        self.tick()
    }

    fn scene(&self) -> &Scene {
        self.sim.scene()
    }

    fn entity(&self, name: &str) -> Result<Entity> {
        self.scene()
            .find_by_name(name)
            .and_then(|uuid| self.scene().entity_by_uuid(uuid))
            .with_context(|| format!("No village entity {name}"))
    }

    fn position(&self, name: &str) -> Result<Vec3> {
        self.scene()
            .world_position_now(self.entity(name)?)
            .with_context(|| format!("position of {name}"))
    }

    fn place_player(&mut self, position: Vec3) -> Result<()> {
        let player = self.entity("Player")?;
        let pose = *self
            .scene()
            .component::<Transform>(player)
            .context("player transform")?;
        let scene = self.sim.scene_mut();
        scene.set_transform(player, Transform { position, ..pose })?;
        Ok(scene.mark_physics_teleport(player)?)
    }

    /// After a talk the camera goes back from the face of the speaker.
    fn wait_for_camera(&mut self) -> Result<()> {
        let camera = self.entity("Chase camera")?;
        let mut before = None;
        for _ in 0..120 {
            let pose = self.scene().component::<Transform>(camera);
            let heading = pose.context("camera transform")?.rotation;
            if before == Some(heading) {
                break;
            }
            before = Some(heading);
            self.tick()?;
        }
        Ok(())
    }

    fn use_target(&mut self, name: &str, from_z: f32) -> Result<()> {
        self.wait_for_camera()?;
        let target = self
            .scene()
            .world_position_now(self.entity(name)?)
            .context("target position")?;
        let player = self.entity("Player")?;
        let pose = *self
            .scene()
            .component::<Transform>(player)
            .context("player transform")?;
        self.sim.scene_mut().set_transform(
            player,
            Transform {
                position: Vec3::new(target.x, 0.91, target.z + from_z),
                ..pose
            },
        )?;
        self.sim.scene_mut().mark_physics_teleport(player)?;
        let camera = self.entity("Chase camera")?;
        let (yaw, _, _) = self
            .scene()
            .component::<Transform>(camera)
            .context("camera transform")?
            .rotation
            .to_euler(EulerRot::YXZ);
        let forward = if from_z < 0.0 {
            std::f32::consts::PI
        } else {
            0.0
        };
        self.input
            .add_mouse_delta(Vec2::new((yaw - forward) / (0.002 * 0.125), 0.0));
        self.tick()?;
        assert_eq!(
            self.sim
                .interaction_target()
                .map(|selected| selected.target),
            self.scene().uuid(self.entity(name)?),
            "camera must be able to target {name}",
        );
        self.tap(Key::E)?;
        Ok(())
    }

    fn widget(&self, panel_id: &str, widget: &str) -> bool {
        self.sim.presentation().model.panels().iter().any(|panel| {
            panel.id == panel_id && panel.widgets().iter().any(|w| w.id() == Some(widget))
        })
    }

    fn ui(&mut self, panel_id: &str, widget: &str, event: UiEvent) -> Result<()> {
        assert!(self.widget(panel_id, widget), "missing {panel_id}/{widget}");
        let panel = self
            .sim
            .presentation()
            .model
            .panels()
            .iter()
            .find(|panel| panel.id == panel_id)
            .context("visible village panel")?;
        let id = panel.widget_id(widget);
        self.sim.presentation_mut().events.insert(id, event);
        self.tick()?;
        self.tick()
    }

    fn click(&mut self, panel: &str, widget: &str) -> Result<()> {
        self.ui(panel, widget, UiEvent::Click)
    }

    fn placed_text(&self, id: &str) -> Option<&limb_ui::PlacedText> {
        let texts = self.sim.presentation().model.texts();
        texts.iter().find(|text| text.id == id)
    }

    /// Whether the player can give this answer now.
    fn has_answer(&self, node: &str, choice: &str) -> bool {
        self.placed_text(&format!("{node}/{choice}"))
            .is_some_and(|text| text.clickable)
    }

    fn answer(&mut self, node: &str, choice: &str) -> Result<()> {
        // One more frame joins a line to the menu that follows it.
        self.tick()?;
        assert!(self.has_answer(node, choice), "missing {node}/{choice}");
        let text = self.placed_text(&format!("{node}/{choice}"));
        let text = text.context("an answer")?;
        let id = text.widget_id();
        // A small one at the side comes nearer first.
        let is_aside = text.width.is_some_and(|width| width < 200.0);
        for _ in 0..if is_aside { 2 } else { 1 } {
            let events = &mut self.sim.presentation_mut().events;
            events.insert(id.clone(), UiEvent::Click);
            self.tick()?;
        }
        self.tick()?;
        self.tick()
    }

    /// What the speaker says must have these words.
    fn check_said(&self, words: &str) {
        let said = self.placed_text("said").map(|text| text.text.as_str());
        assert!(
            said.is_some_and(|said| said.contains(words)),
            "{words:?} is not in {said:?}"
        );
    }

    fn player_items(&self, id: &str) -> u32 {
        self.sim
            .game_inventory("player")
            .map_or(0, |inventory| item_count(inventory, id))
    }

    fn chest_items(&self, id: &str) -> Result<u32> {
        let chest = self
            .scene()
            .component::<Inventory>(self.entity("Supply chest")?)
            .context("authored chest inventory")?;
        Ok(item_count(&chest, id))
    }

    fn transfer(
        &mut self,
        from: (&str, &str),
        to: (&str, &str),
        id: &str,
        index: usize,
        count: u32,
    ) -> Result<()> {
        let find = |(panel_id, widget_id)| {
            self.sim
                .presentation()
                .model
                .panels()
                .iter()
                .find(|panel| panel.id == panel_id)
                .map(|panel| panel.widget_id(widget_id))
                .context("visible inventory grid")
        };
        let slot = || match id {
            "straw_hat" => Ok("head".to_owned()),
            "lantern" | "club" | "short_sword" | "bow" => Ok("hand_right".to_owned()),
            "satchel" => Ok("back".to_owned()),
            _ => anyhow::bail!("no equipment slot for {id}"),
        };
        let equipment_source = if from.1 == "equipment" {
            Some(EquipmentOrigin {
                entity: self
                    .scene()
                    .uuid(self.entity("Player")?)
                    .context("player UUID")?,
                slot: slot()?,
            })
        } else {
            None
        };
        let equipment_target = (to.1 == "equipment").then(slot).transpose()?;
        let event = UiEvent::ItemTransfer(Box::new(ItemTransfer {
            from: find(from)?,
            to: find(to)?,
            item_id: id.into(),
            index,
            count,
            equipment_source,
            equipment_target,
        }));
        self.ui(from.0, from.1, event)
    }

    fn check_node(&self, node: &str) {
        assert_eq!(
            self.sim.dialogue().map(|state| state.node.as_str()),
            Some(node)
        );
    }

    fn check_scene(&self, path: &str) {
        assert_eq!(
            self.sim.active_scene().map(ToString::to_string).as_deref(),
            Some(path)
        );
    }

    fn fact(&self, key: &str, value: &Fact) -> Result<()> {
        assert_eq!(self.sim.facts().get(key)?, Some(value), "{key}");
        Ok(())
    }

    fn journal(&self, keys: &[&str], status: JournalStatus) {
        assert_eq!(
            self.sim.journal().groups().collect::<Vec<_>>(),
            [("mill-bell", status)]
        );
        let entries = self
            .sim
            .journal()
            .entries(Some("mill-bell"))
            .collect::<Vec<_>>();
        let actual_keys = entries
            .iter()
            .filter_map(|entry| match &entry.content {
                JournalContent::Game { key, .. } => Some(key.as_str()),
                JournalContent::Note(_) => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(actual_keys.as_slice(), keys);
    }

    fn check_note(&self) {
        assert!(matches!(
            &self.sim.journal().all_entries()[0].content,
            JournalContent::Game { edited: Some(edit), .. } if edit == NOTE
        ));
    }
}

fn item_count(inventory: &Inventory, id: &str) -> u32 {
    inventory
        .stacks
        .iter()
        .filter(|stack| stack.id == id)
        .map(|stack| stack.count)
        .sum()
}

#[test]
fn village_quest_restores_reputation_journal_dialogue_and_interior() -> Result<()> {
    let project = Project::open(root())?;
    let slots = tempfile::tempdir()?;
    let store = SlotStore::new(slots.path().into(), project.id().into());
    let mut run = Run::open(&project, store.clone())?;
    assert_eq!(run.sim.presentation().game_title(), Some("Alderbrook"));
    assert!(run.sim.journal().all_entries().is_empty());

    run.use_target("Elin", 1.05)?;
    run.check_said("New to Alderbrook?");
    run.answer("hub", "insult")?;
    run.fact("village.reputation", &Fact::Number(-1.0))?;
    run.check_said("Mind your words.");
    assert!(!run.has_answer("hub", "bell"));
    assert!(run.has_answer("hub", "refusal"));
    run.answer("hub", "goodbye")?;

    run.use_target("Repair the sign", 1.10)?;
    run.fact("village.reputation", &Fact::Number(1.0))?;
    assert!(run.scene().find_by_name("Repair the sign").is_none());
    run.use_target("Elin", 1.05)?;
    run.check_said("Back already?");
    run.answer("hub", "bell")?;
    run.check_said("The mill bell hasn't rung");
    run.fact("bell.briefed", &Fact::Bool(true))?;
    let briefing = "journal-bell-briefing";
    let pickup = "journal-bell-weight";
    let ending = "journal-bell-restored";
    run.journal(&[briefing], JournalStatus::Active);

    // In the dialogue, edit the existing game entry using the actual journal
    // text-area, then load the live conversation in a fresh Simulation.
    run.tap(Key::Tab)?;
    run.ui("journal", "entry-1", UiEvent::Text(NOTE.into()))?;
    run.check_note();
    run.tap(Key::F5)?;
    let saved = store.load("quick")?;
    assert_eq!(saved.active_scene, village::STREET);
    assert_eq!(saved.journal.all_entries(), run.sim.journal().all_entries());
    drop(run);

    let mut run = Run::open(&project, store.clone())?;
    run.tap(Key::F9)?;
    run.tick()?;
    run.check_said("The mill bell hasn't rung");
    run.check_note();
    run.fact("village.reputation", &Fact::Number(1.0))?;
    run.answer("hub", "goodbye")?;
    if run.widget("journal", "close-journal") {
        run.click("journal", "close-journal")?;
    }

    run.use_target("Mill entrance", 1.2)?;
    run.check_scene(village::MILL);
    run.use_target("Brass counterweight", 1.35)?;
    assert_eq!(run.player_items("counterweight"), 1);
    assert!(run.scene().find_by_name("Brass counterweight").is_none());
    run.journal(&[briefing, pickup], JournalStatus::Active);
    run.tap(Key::F5)?;
    assert_eq!(store.load("quick")?.active_scene, village::MILL);

    run.use_target("Mill exit", -1.32)?;
    run.check_scene(village::STREET);
    run.use_target("Mill entrance", 1.2)?;
    assert!(
        run.scene().find_by_name("Brass counterweight").is_none(),
        "item respawned at scene entry"
    );

    drop(run);
    let mut run = Run::open(&project, store)?;
    run.tap(Key::F9)?;
    run.check_scene(village::MILL);
    assert_eq!(
        run.player_items("counterweight"),
        1,
        "slot lost the player inventory"
    );
    assert!(
        run.scene().find_by_name("Brass counterweight").is_none(),
        "item respawned from slot"
    );
    run.check_note();
    run.journal(&[briefing, pickup], JournalStatus::Active);
    run.use_target("Supply chest", 1.30)?;
    run.transfer(
        ("chest-inventory", "chest"),
        ("player-inventory", "equipment"),
        "straw_hat",
        2,
        1,
    )?;
    run.click("player-inventory", "close-inventory")?;
    run.use_target("Mill exit", -1.32)?;
    run.use_target("Elin", 1.05)?;
    run.check_said("That is a good hat.");
    assert!(!run.has_answer("hub", "bell"));
    run.answer("hub", "bring")?;
    run.answer("offer_return", "return")?;
    run.check_node("restored");
    assert_eq!(
        run.player_items("counterweight"),
        0,
        "dialogue did not take the returned item"
    );
    run.journal(&[briefing, pickup, ending], JournalStatus::Done);
    run.check_note();
    run.fact("bell.restored", &Fact::Bool(true))?;
    run.fact("village.reputation", &Fact::Number(3.0))?;
    for name in [
        "Elin",
        "Rowan",
        "Player",
        "Chase camera",
        "Alderbrook HUD",
        "Working waterwheel",
    ] {
        let uuid = run.scene().uuid(run.entity(name)?).context("script UUID")?;
        assert!(!run.sim.is_script_faulted(uuid), "{name} script faulted");
    }
    Ok(())
}

#[test]
fn village_inventory_hud_and_chest_move_items_both_ways_and_keep_the_contents() -> Result<()> {
    let project = Project::open(root())?;
    let slots = tempfile::tempdir()?;
    let store = SlotStore::new(slots.path().into(), project.id().into());
    let mut run = Run::open(&project, store.clone())?;

    run.tap(Key::I)?;
    assert!(run.widget("player-inventory", "player"));
    assert!(!run.widget("chest-inventory", "chest"));
    run.tap(Key::I)?;
    assert!(!run.widget("player-inventory", "player"));
    run.use_target("Orchard apples", 1.15)?;
    assert_eq!(run.player_items("apple"), 2);
    assert!(run.scene().find_by_name("Orchard apples").is_none());

    run.use_target("Mill entrance", 1.2)?;
    run.check_scene(village::MILL);
    assert_eq!(run.player_items("apple"), 2);
    run.use_target("Supply chest", 1.30)?;
    let player = ("player-inventory", "player");
    let chest = ("chest-inventory", "chest");
    assert!(run.widget(player.0, player.1) && run.widget(chest.0, chest.1));
    assert_eq!(run.chest_items("apple")?, 4);
    run.transfer(player, chest, "apple", 0, 1)?;
    assert_eq!(run.player_items("apple"), 1);
    assert_eq!(run.chest_items("apple")?, 5);
    run.transfer(chest, player, "apple", 0, 2)?;
    assert_eq!(run.player_items("apple"), 3);
    assert_eq!(run.chest_items("apple")?, 3);
    run.click("player-inventory", "close-inventory")?;
    run.tap(Key::F5)?;

    run.use_target("Mill exit", -1.32)?;
    run.check_scene(village::STREET);
    assert!(run.scene().find_by_name("Orchard apples").is_none());
    run.use_target("Mill entrance", 1.2)?;
    assert_eq!(run.chest_items("apple")?, 3);
    drop(run);

    let mut run = Run::open(&project, store)?;
    run.tap(Key::F9)?;
    run.check_scene(village::MILL);
    assert_eq!(run.player_items("apple"), 3);
    assert_eq!(run.chest_items("apple")?, 3);
    Ok(())
}

#[test]
fn village_gear_transfers_survives_scenes_and_changes_elins_greeting() -> Result<()> {
    let project = Project::open(root())?;
    let slots = tempfile::tempdir()?;
    let store = SlotStore::new(slots.path().into(), project.id().into());
    let mut run = Run::open(&project, store.clone())?;
    let attached = |run: &Run, bone: &str| -> Result<bool> {
        let player = run.entity("Player")?;
        let owner = run.scene().uuid(player).context("player UUID")?;
        Ok(run.scene().children(player).is_some_and(|children| {
            children.0.iter().any(|&child| {
                run.scene()
                    .component::<BoneAttachment>(child)
                    .is_some_and(|attachment| attachment.owner == owner && attachment.bone == bone)
            })
        }))
    };

    run.use_target("Traveler lantern", 1.15)?;
    assert_eq!(run.player_items("lantern"), 1);
    let pack = ("player-inventory", "player");
    let gear = ("player-inventory", "equipment");
    let chest = ("chest-inventory", "chest");
    run.tap(Key::I)?;
    assert!(run.widget(gear.0, gear.1));
    run.transfer(pack, gear, "lantern", 0, 1)?;
    assert_eq!(run.player_items("lantern"), 0);
    assert!(attached(&run, "right.hand")?);
    run.tap(Key::I)?;

    run.use_target("Mill entrance", 1.2)?;
    run.check_scene(village::MILL);
    assert!(attached(&run, "right.hand")?);
    run.use_target("Supply chest", 1.30)?;
    run.transfer(chest, gear, "straw_hat", 2, 1)?;
    assert_eq!(run.chest_items("straw_hat")?, 0);
    assert!(attached(&run, "head")?);
    run.transfer(chest, gear, "satchel", 2, 1)?;
    assert!(attached(&run, "chest")?);
    run.transfer(gear, pack, "satchel", 2, 1)?;
    assert!(!attached(&run, "chest")?);
    assert_eq!(run.player_items("satchel"), 1);
    run.click(pack.0, "close-inventory")?;
    run.tap(Key::F5)?;

    let snapshot = store.load("quick")?;
    assert_eq!(snapshot.equipment["player"]["head"].id, "straw_hat");
    assert_eq!(snapshot.equipment["player"]["hand_right"].id, "lantern");
    assert!(!snapshot.equipment["player"].contains_key("back"));

    let mut run = Run::open(&project, store)?;
    run.tap(Key::F9)?;
    run.check_scene(village::MILL);
    assert!(attached(&run, "head")?);
    assert!(attached(&run, "right.hand")?);
    run.use_target("Mill exit", -1.32)?;
    run.check_scene(village::STREET);
    assert!(attached(&run, "head")?);
    run.use_target("Elin", 1.05)?;
    run.check_said("That is a good hat.");
    run.answer("hub", "goodbye")?;
    run.tap(Key::I)?;
    run.transfer(gear, pack, "straw_hat", 0, 1)?;
    assert_eq!(run.player_items("straw_hat"), 1);
    assert!(!attached(&run, "head")?);
    run.tap(Key::I)?;
    run.use_target("Elin", 1.05)?;
    run.check_said("Back already?");
    Ok(())
}

#[test]
fn village_player_walk_rate_follows_motion_and_returns_to_idle() -> Result<()> {
    let project = Project::open(root())?;
    let slots = tempfile::tempdir()?;
    let mut run = Run::open(
        &project,
        SlotStore::new(slots.path().into(), project.id().into()),
    )?;
    let player = run.entity("Player")?;
    assert_eq!(
        run.scene().animation(player).context("idle playback")?.name,
        "idle"
    );
    run.input.press(Key::W);
    for _ in 0..24 {
        run.tick()?;
    }
    {
        let pose = run.scene().animation(player).context("walking playback")?;
        assert_eq!(pose.name, "walk");
        assert!(
            (1.45..=1.8).contains(&pose.speed),
            "walk rate {}",
            pose.speed
        );
    }
    run.input.release(Key::W);
    for _ in 0..24 {
        run.tick()?;
    }
    assert_eq!(
        run.scene()
            .animation(player)
            .context("resting playback")?
            .name,
        "idle"
    );
    Ok(())
}

#[test]
fn village_chatter_changes_after_nightfall() -> Result<()> {
    let project = Project::open(root())?;
    let slots = tempfile::tempdir()?;
    let mut run = Run::open(
        &project,
        SlotStore::new(slots.path().into(), project.id().into()),
    )?;

    run.use_target("Elin", 1.05)?;
    run.answer("hub", "weather")?;
    run.check_said("In the daytime");
    run.tap(Key::Escape)?;
    assert!(run.sim.dialogue().is_none());

    // The sample's wait binding moves from 07:59 to 20:59. Elin has come
    // back to the notice board by this time; the night branch is visible.
    for _ in 0..13 {
        run.tap(Key::BracketRight)?;
    }
    assert_eq!(run.sim.clock().time().hour, 20);
    run.use_target("Elin", 1.05)?;
    run.answer("hub", "weather")?;
    run.check_said("At night");
    Ok(())
}

#[test]
fn alderbrook_has_the_standard_arc_of_answers() {
    let standard = include_str!("../../../assets/scripts/std/answer_arc.luau");
    let own = include_str!("../../../examples/village/assets/scripts/std/answer_arc.luau");
    assert_eq!(standard, own);
}

#[test]
fn village_answers_open_a_second_arc_and_keys_lead_back() -> Result<()> {
    let project = Project::open(root())?;
    let slots = tempfile::tempdir()?;
    let store = SlotStore::new(slots.path().into(), project.id().into());
    let mut run = Run::open(&project, store)?;
    let clickable = |run: &Run, id: &str| run.placed_text(id).map(|text| text.clickable);
    run.wait_for_camera()?;
    let away = run.position("Chase camera")?;

    run.use_target("Elin", 1.05)?;
    run.tick()?;
    // Bell, weather and village can be answered, the rest waits at the side.
    assert_eq!(clickable(&run, "hub/bell"), Some(true));
    let long = "This village is falling apart.";
    assert_ne!(run.placed_text("hub/insult").context("side")?.text, long);
    run.input.add_mouse_wheel(-1.0);
    for _ in 0..60 {
        run.tick()?;
    }
    assert_eq!(run.placed_text("hub/insult").context("near")?.text, long);
    // The wheel has moved the keys along: Q is the weather, W the village.
    run.tap(Key::W)?;
    run.tick()?;
    run.check_said("It is a small place");
    assert_eq!(clickable(&run, "hub/about"), Some(false));
    assert_eq!(clickable(&run, "about/mill"), Some(true));
    run.tap(Key::Q)?;
    run.tick()?;
    run.check_said("Rowan's.");
    assert_eq!(clickable(&run, "about/mill"), Some(true));

    // The face is above the words, and the camera is near it.
    for _ in 0..120 {
        run.tick()?;
    }
    let (camera, elin) = (run.position("Chase camera")?, run.position("Elin")?);
    let distance = (camera - elin).length();
    assert!(distance < 1.8, "{distance} m from the speaker");

    run.tap(Key::A)?;
    run.check_said("New to Alderbrook?");
    assert_eq!(clickable(&run, "hub/about"), Some(true));
    assert!(run.placed_text("about/mill").is_none());
    run.answer("hub", "about")?;
    run.tap(Key::D)?;
    run.check_node("hub");
    run.tap(Key::C)?;
    assert!(run.sim.dialogue().is_none());
    run.wait_for_camera()?;
    let (camera, player) = (run.position("Chase camera")?, run.position("Player")?);
    let start = Vec3::new(0.0, 0.92, 4.9);
    assert!(((camera - player).length() - (away - start).length()).abs() < 0.5);
    Ok(())
}

/// Every text of a picture, and whether a word of it is broken.
fn placed(shapes: &[egui::epaint::ClippedShape]) -> Vec<(String, egui::Rect, bool)> {
    let mut texts: Vec<(String, egui::Rect, bool)> = Vec::new();
    for shape in shapes {
        // Its shadows are other colors of the same text.
        let egui::Shape::Text(text) = &shape.shape else {
            continue;
        };
        if text.override_text_color.is_some() || text.galley.rect.size().min_elem() <= 0.0 {
            continue;
        }
        let rows: Vec<_> = text.galley.rows.iter().map(|row| row.row.text()).collect();
        let broken = rows.windows(2).any(|rows| {
            let ends = rows[0].chars().next_back();
            let starts = rows[1].chars().next();
            ends.is_some_and(char::is_alphanumeric) && starts.is_some_and(char::is_alphanumeric)
        });
        let rect = text.visual_bounding_rect();
        texts.push((text.galley.text().to_owned(), rect, broken));
    }
    texts
}

#[test]
fn village_answers_stay_readable_with_large_letters() -> Result<()> {
    let project = Project::open(root())?;
    let slots = tempfile::tempdir()?;
    let size = egui::vec2(1280.0, 720.0);
    // Russian words are the longer ones.
    for (language, scales) in [("en", vec![2.5]), ("ru", vec![1.0, 2.0, 2.5])] {
        for scale in scales {
            let store = SlotStore::new(slots.path().into(), project.id().into());
            let mut run = Run::open(&project, store)?;
            let mut settings = PlayerSettings::load_at(&project, slots.path().join("settings.ron"));
            settings.set_language(language)?;
            settings.set_ui_scale(scale)?;
            run.sim.presentation_mut().set_player_settings(settings);
            let mut host = limb_ui_egui::UiHost::new(project.assets_root());
            let (theme, fonts, _) = limb_localization::load_theme(project.root());
            host.configure(&theme, &fonts);
            let mut check = |run: &mut Run, node: &str, journal: bool| -> Result<()> {
                run.check_node(node);
                let mut shapes = Vec::new();
                for _ in 0..60 {
                    let input = egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                        ..Default::default()
                    };
                    let model = &run.sim.presentation().model;
                    let mut shown = host.run(input, model, scale, true);
                    shown.output.textures_delta.clear();
                    shapes = shown.output.shapes;
                    run.sim.presentation_mut().events = shown.events;
                    run.tick()?;
                }
                let place = format!("{node}, {language}, {scale}, journal {journal}");
                let texts = placed(&shapes);
                let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, size / scale);
                let said = run.placed_text("said").map(|said| said.text.clone());
                // The journal of large letters takes the whole screen.
                assert_eq!(said.is_some(), !journal || scale < 2.0, "{place}");
                assert!(said.is_none_or(|said| texts.iter().any(|it| it.0 == said)));
                for (index, (text, rect, broken)) in texts.iter().enumerate() {
                    assert!(!broken, "{place}: {text}");
                    let own = run.sim.presentation().model.texts();
                    if !own.iter().any(|it| it.text == *text) {
                        continue;
                    }
                    assert!(screen.contains_rect(*rect), "{place}: {text} at {rect}");
                    for (other, (beside, at, _)) in texts.iter().enumerate() {
                        let both = rect.intersect(*at);
                        assert!(
                            index == other || both.width().min(both.height()) < 3.0,
                            "{place}: {text} at {rect}, {beside} at {at}"
                        );
                    }
                }
                Ok(())
            };
            run.use_target("Elin", 1.05)?;
            check(&mut run, "hub", false)?;
            run.tap(Key::Q)?;
            check(&mut run, "hub", false)?;
            run.tap(Key::E)?;
            check(&mut run, "about", false)?;
            run.tap(Key::Tab)?;
            check(&mut run, "about", true)?;
        }
    }
    Ok(())
}

#[test]
fn village_miller_talks_about_topics_that_the_player_has_heard_of() -> Result<()> {
    let project = Project::open(root())?;
    let slots = tempfile::tempdir()?;
    let store = SlotStore::new(slots.path().into(), project.id().into());
    let mut run = Run::open(&project, store)?;

    run.use_target("Rowan", 1.05)?;
    run.tick()?;
    run.check_node("first");
    // The greeting names the mill, and with it he tells about the bell.
    for topic in ["topic-mill", "topic-bell"] {
        assert!(run.widget("topic-list", topic), "{topic}");
    }
    assert!(!run.widget("topic-list", "topic-brook"));
    run.ui("topics:first", "line", UiEvent::Text("mill".into()))?;
    run.check_node("grandfather");
    run.click("topic-list", "topic-brook")?;
    run.check_node("water");
    run.click("topic-list", "topic-bell")?;
    run.ui(
        "topics:silent",
        "line",
        UiEvent::Text("counterweight".into()),
    )?;
    // A question is answered before the talk goes on.
    assert!(!run.widget("topic-list", "topic-mill"));
    run.click("topics:lost", "choice-blame")?;
    run.check_node("offended");
    assert!(run.widget("topic-list", "topic-counterweight"));
    run.tap(Key::C)?;
    assert!(run.sim.dialogue().is_none());
    Ok(())
}

#[test]
fn village_look_follows_the_clock_and_survives_toggling_scenes_and_slots() -> Result<()> {
    let logs = limb_core::logging::LogBuffer::new(128);
    use tracing_subscriber::layer::SubscriberExt;
    let _log = tracing::subscriber::set_default(tracing_subscriber::registry().with(logs.clone()));

    let project = Project::open(root())?;
    let slots = tempfile::tempdir()?;
    let store = SlotStore::new(slots.path().into(), project.id().into());
    let mut run = Run::open(&project, store.clone())?;
    let look = |r: &Run| Ok::<_, anyhow::Error>(r.scene().post_process(r.entity("Chase camera")?));

    let day = look(&run)?.context("outdoor camera look")?;
    let day_light = run.sim.day_cycle_sample().context("outdoor daylight rig")?;
    let day_grade = day.grading.context("outdoor grading")?;
    let day_fog = day.fog.context("outdoor fog")?;
    assert!(day.bloom.is_some());

    for _ in 0..10 {
        run.tap(Key::BracketRight)?;
    }
    let sunset = look(&run)?.context("sunset camera look")?;
    assert!(sunset.grading.context("sunset grading")?.temperature > day_grade.temperature);
    for _ in 0..5 {
        run.tap(Key::BracketRight)?;
    }
    let night = look(&run)?.context("night camera look")?;
    assert!(
        night.grading.context("night grading")?.temperature < day_grade.temperature,
        "at {:?}: day={day_grade:?}, night={:?}, logs={:?}",
        run.sim.clock().time(),
        night.grading,
        logs.snapshot()
    );
    let night_fog = night.fog.context("night fog")?;
    assert!(night_fog.density > day_fog.density);
    assert!(night_fog.color[0] < day_fog.color[0] * 0.25);
    let moon = run.sim.day_cycle_sample().context("night daylight rig")?;
    assert!(moon.illuminance < day_light.illuminance);
    assert!(moon.environment < day_light.environment);

    run.tap(Key::F6)?;
    assert_eq!(look(&run)?, None);
    assert!(
        run.sim
            .day_cycle_sample()
            .context("F6 only switches post-processing")?
            .illuminance
            < day_light.illuminance
    );
    run.use_target("Mill entrance", 1.2)?;
    run.check_scene(village::MILL);
    assert_eq!(look(&run)?, None, "F6 applies across the door");
    assert!(
        run.sim.day_cycle_sample().is_none(),
        "mill lighting stays authored"
    );
    run.tap(Key::F6)?;
    let inside = look(&run)?.context("mill camera look")?;
    assert!(inside.fog.is_none() && inside.bloom.is_none());
    assert_ne!(inside.grading, night.grading);
    let authored = SceneFile::read(&project.assets_root().join(village::MILL))?.into_scene(
        &mut DeserializeContext::new(&mut run.assets),
        &ComponentRegistry::new(),
    )?;
    let authored_camera = authored
        .find_by_name("Chase camera")
        .context("authored mill camera")?;
    let authored_camera = authored
        .entity_by_uuid(authored_camera)
        .context("authored mill camera entity")?;
    assert_eq!(Some(inside), authored.post_process(authored_camera));
    for _ in 0..24 {
        run.tap(Key::BracketRight)?;
        assert_eq!(
            look(&run)?,
            Some(inside),
            "the mill's authored grade is time-independent"
        );
    }

    run.tap(Key::F5)?;
    run.tap(Key::F6)?;
    assert_eq!(look(&run)?, None);
    drop(run);
    let mut run = Run::open(&project, store)?;
    run.tap(Key::F9)?;
    run.check_scene(village::MILL);
    assert_eq!(look(&run)?, Some(inside));
    run.use_target("Mill exit", -1.32)?;
    run.check_scene(village::STREET);
    assert_eq!(look(&run)?, Some(night));
    Ok(())
}
