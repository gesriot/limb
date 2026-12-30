use std::fs;

use egui::{Event, Key, Modifiers, PointerButton, vec2};
use glam::{Mat4, Quat, Vec2};
use limb_core::logging::LogBuffer;
use limb_scene::{PrefabAsset, SceneFile, ScriptPropValue};

use super::*;
use crate::{state::Primitive, test_models::box_glb, test_window::Window};

/// A project folder with one file of each kind that goes into a scene.
struct Fixture {
    folder: tempfile::TempDir,
    state: EditorState,
}

const CRATE: (Vec3, Vec3) = (Vec3::new(4.0, -3.0, 1.0), Vec3::new(6.0, 1.0, 2.0));

impl Fixture {
    fn new() -> Result<Self> {
        let folder = tempfile::tempdir()?;
        for (file, bytes) in [
            ("crate.glb", box_glb(&[CRATE])),
            (
                "arm.glb",
                crate::asset_browser::skinned_arm_fixture::skinned_arm_glb(),
            ),
            ("bell.ogg", Vec::new()),
            ("door.luau", b"return {}".to_vec()),
            ("gate.luau", b"return {}".to_vec()),
            ("notes.ron", b"()".to_vec()),
        ] {
            fs::write(folder.path().join(file), bytes)?;
        }
        let state = EditorState::with_root(folder.path(), LogBuffer::new(8))?;
        Ok(Self { folder, state })
    }

    /// Open a prefab whose root is moved, turned and scaled.
    fn open_prefab(&mut self) -> Result<Uuid> {
        self.state.create_entity(None, Some(Primitive::Cube))?;
        let root = self.state.selected.context("the prefab root")?;
        let entity = self.state.resolve(root)?;
        self.state.scene_mut().set_transform(
            entity,
            Transform {
                position: Vec3::new(1.0, 2.0, 3.0),
                rotation: Quat::from_rotation_y(0.7),
                scale: Vec3::splat(2.0),
            },
        )?;
        let file = self.state.scene_document()?;
        PrefabAsset::try_from_scene_file(file.clone())?;
        self.state.load_scene("lamp.prefab.ron".parse()?, file)?;
        Ok(root)
    }

    fn bounds(&self, uuid: Uuid) -> Result<Aabb> {
        let mut scene = self.state.scene().clone_scene(&self.state.components)?;
        drawn_bounds(&mut scene, &self.state.assets, uuid)?.context("the object is visible")
    }

    fn document(&self) -> Result<SceneFile> {
        self.state.scene_document()
    }

    fn undo(&mut self) -> Result<()> {
        self.state.undo_or_redo(false)
    }
}

fn bottom(bounds: Aabb) -> Vec3 {
    bounds.center().with_y(bounds.min().y)
}

#[track_caller]
fn assert_near(actual: Vec3, expected: Vec3) {
    assert!(
        actual.abs_diff_eq(expected, 1e-4),
        "{actual} is not {expected}"
    );
}

#[test]
fn a_model_stands_on_the_point_with_the_middle_of_its_bottom() -> Result<()> {
    let mut fixture = Fixture::new()?;
    let empty = fixture.document()?;
    // The arm is skinned: its pose places it, not the nodes of the scene.
    for file in ["crate.glb", "arm.glb"] {
        let point = Vec3::new(3.0, 1.5, -2.0);
        fixture.state.drop_in_viewport(&file.parse()?, point)?;
        let uuid = fixture.state.selected.context("the model is selected")?;
        let bounds = fixture.bounds(uuid)?;
        assert_near(bottom(bounds), point);
        if file == "crate.glb" {
            assert_near(bounds.max() - bounds.min(), CRATE.1 - CRATE.0);
        }
        let placed = fixture.document()?;
        fixture.undo()?;
        assert_eq!(fixture.document()?, empty, "one Undo step for {file}");
        fixture.state.undo_or_redo(true)?;
        assert_eq!(fixture.document()?, placed);
        fixture.undo()?;
    }
    Ok(())
}

#[test]
fn a_ray_that_misses_everything_ends_five_metres_from_the_camera() -> Result<()> {
    let eye = Vec3::new(1.0, 4.0, 5.0);
    let ray = |target: Vec3| {
        let view = Mat4::look_at_rh(eye, target, Vec3::Y);
        let projection = Mat4::perspective_rh(0.8, 1.0, 0.1, 100.0);
        PickingRay::from_viewport(projection * view, Vec2::splat(0.5)).context("a camera ray")
    };
    let down = ray(Vec3::X)?;
    assert_eq!(drop_point(down, eye, Some(2.0)), down.point_at(2.0));
    assert_near(drop_point(down, eye, None), Vec3::X);
    for target in [
        eye + Vec3::Y * 0.5 - Vec3::Z,
        eye - Vec3::Z,
        // It meets the ground far behind the end of the picture.
        eye - Vec3::new(0.0, 0.001, 1.0),
    ] {
        let point = drop_point(ray(target)?, eye, None);
        assert_near(point, eye + (target - eye).normalize() * 5.0);
    }
    Ok(())
}

#[test]
fn a_sound_becomes_an_object_at_the_point() -> Result<()> {
    let mut fixture = Fixture::new()?;
    let empty = fixture.document()?;
    let point = Vec3::new(-1.0, 0.25, 8.0);
    fixture
        .state
        .drop_in_viewport(&"bell.ogg".parse()?, point)?;
    let entity = fixture
        .state
        .resolve(fixture.state.selected.context("selected")?)?;
    let scene = fixture.state.scene();
    assert_eq!(scene.component::<Tag>(entity).context("a name")?.0, "bell");
    assert_eq!(
        scene
            .component::<AudioSource>(entity)
            .context("a sound")?
            .clip,
        "bell.ogg"
    );
    assert_eq!(local_transform(scene, entity)?.position, point);
    fixture.undo()?;
    assert_eq!(fixture.document()?, empty);
    Ok(())
}

#[test]
fn an_open_prefab_takes_new_objects_under_its_root_but_no_prefab() -> Result<()> {
    let mut fixture = Fixture::new()?;
    let root = fixture.open_prefab()?;
    let point = Vec3::new(3.0, 1.5, -2.0);
    for file in ["crate.glb", "bell.ogg"] {
        fixture.state.drop_in_viewport(&file.parse()?, point)?;
        let uuid = fixture.state.selected.context("selected")?;
        let entity = fixture.state.resolve(uuid)?;
        let scene = fixture.state.scene();
        assert_eq!(
            scene.parent(entity).and_then(|parent| scene.uuid(parent)),
            Some(root)
        );
        if file == "crate.glb" {
            assert_near(bottom(fixture.bounds(uuid)?), point);
        } else {
            let position = local_transform(scene, entity)?.position;
            let world = parent_matrix(scene, entity)?.transform_point3(position);
            assert_near(world, point);
        }
        // It can still be saved: a prefab has one root.
        PrefabAsset::try_from_scene_file(fixture.document()?)?;
    }
    let before = fixture.document()?;
    let error = fixture
        .state
        .drop_in_viewport(&"other.prefab.ron".parse()?, point)
        .expect_err("a nested prefab");
    assert!(error.to_string().contains("prefab inside a prefab"));
    assert_eq!(fixture.document()?, before);
    // Add to Scene and Hierarchy follow the same rule.
    fixture
        .state
        .import_gltf(&"crate.glb".parse()?, None, None)?;
    assert_eq!(fixture.state.scene().roots().len(), 1);
    Ok(())
}

#[test]
fn a_script_goes_to_an_object_and_a_second_one_asks_first() -> Result<()> {
    let mut fixture = Fixture::new()?;
    let state = &mut fixture.state;
    state.create_entity(None, None)?;
    let owner = state.selected.context("selected")?;
    let without = state.scene_document()?;
    let script = |state: &EditorState| -> Result<Option<String>> {
        let entity = state.resolve(owner)?;
        let script = state.scene().component::<ScriptComponent>(entity);
        Ok(script.map(|script| script.path.clone()))
    };
    state.attach_script(owner, &"door.luau".parse()?)?;
    assert_eq!(script(state)?.as_deref(), Some("door.luau"));
    assert!(state.take_document().is_none(), "nothing to ask about");
    state.undo_or_redo(false)?;
    assert_eq!(state.scene_document()?, without);
    state.undo_or_redo(true)?;

    // The properties of the old script come back with it.
    state.begin_edit(owner, SCRIPT)?;
    let entity = state.resolve(owner)?;
    let mut door = ScriptComponent::new("door.luau");
    door.props
        .insert("open".into(), ScriptPropValue::Bool(true));
    state.scene_mut().set_script(entity, door)?;
    state.finish_edit()?;
    let with_door = state.scene_document()?;

    let gate: AssetPath = "gate.luau".parse()?;
    state.attach_script(owner, &gate)?;
    assert_eq!(script(state)?.as_deref(), Some("door.luau"));
    let question = state.take_document().context("a question")?;
    assert!(matches!(
        &question,
        toolbar::Action::ReplaceScript { path, .. } if *path == gate
    ));
    state.replace_script(owner, &gate)?;
    assert_eq!(script(state)?.as_deref(), Some("gate.luau"));
    state.undo_or_redo(false)?;
    assert_eq!(state.scene_document()?, with_door);

    // The same script again is not an edit.
    state.attach_script(owner, &"door.luau".parse()?)?;
    assert!(state.take_document().is_none());
    assert_eq!(state.scene_document()?, with_door);
    Ok(())
}

#[test]
fn viewport_marks_and_takes_only_the_files_it_can_place() -> Result<()> {
    let mut fixture = Fixture::new()?;
    let state = &mut fixture.state;
    let mut window = Window::new();
    // Dropping does not wait for the focus of the window.
    window.focused = false;
    window.frame(state, vec![]);
    let pos = window.frame(state, vec![]).viewport()?;
    for (file, takes) in [
        ("crate.glb", true),
        ("bell.ogg", true),
        ("lamp.prefab.ron", true),
        ("door.luau", false),
        ("notes.ron", false),
    ] {
        let picture = window.drop_asset(state, file, pos)?;
        assert_eq!(picture.framed_at(pos), takes, "{file}");
        let dropped = window.dock.take_viewport_drop();
        assert_eq!(dropped.is_some(), takes, "{file}");
        if let Some((dropped, uv)) = dropped {
            assert!(matches!(dropped, Dropped::Asset(path) if path.to_string() == file));
            assert!(uv.abs_diff_eq(Vec2::new(0.5, 0.6), 0.01), "{uv}");
        }
    }
    state.play()?;
    let picture = window.drop_asset(state, "crate.glb", pos)?;
    assert!(!picture.framed_at(pos));
    assert!(picture.says("Stop the game first"));
    assert!(window.dock.take_viewport_drop().is_none());
    state.stop();

    fixture.open_prefab()?;
    let state = &mut fixture.state;
    let picture = window.drop_asset(state, "other.prefab.ron", pos)?;
    assert!(!picture.framed_at(pos));
    assert!(picture.says("prefab inside a prefab"));
    assert!(window.dock.take_viewport_drop().is_none());
    drop(fixture.folder);
    Ok(())
}

#[test]
fn hierarchy_rows_take_scripts_and_the_question_defaults_to_cancel() -> Result<()> {
    let mut fixture = Fixture::new()?;
    let state = &mut fixture.state;
    state.create_entity(None, None)?;
    let owner = state.selected.context("selected")?;
    state.rename_entity(owner, "Gatekeeper".into())?;
    // Then Inspector does not repeat the name.
    state.select_from_viewport(None)?;
    let script = |state: &EditorState| -> Result<Option<String>> {
        let entity = state.resolve(owner)?;
        let script = state.scene().component::<ScriptComponent>(entity);
        Ok(script.map(|script| script.path.clone()))
    };
    let mut window = Window::new();
    window.frame(state, vec![]);
    let row = window.frame(state, vec![]).text("Gatekeeper")?;
    let below = row + vec2(0.0, 60.0);

    for (file, place) in [("bell.ogg", row), ("notes.ron", row), ("door.luau", below)] {
        let picture = window.drop_asset(state, file, place)?;
        assert!(!picture.framed_at(place), "{file}");
    }
    assert_eq!(script(state)?, None);
    assert_eq!(state.scene().roots().len(), 1);

    let picture = window.drop_asset(state, "door.luau", row)?;
    assert!(picture.framed_at(row));
    assert_eq!(script(state)?.as_deref(), Some("door.luau"));

    // Enter answers with the safe choice.
    window.drop_asset(state, "gate.luau", row)?;
    assert!(window.frame(state, vec![]).says("Replace the script?"));
    window.key(state, Key::Enter);
    assert!(!window.frame(state, vec![]).says("Replace the script?"));
    assert_eq!(script(state)?.as_deref(), Some("door.luau"));

    window.drop_asset(state, "gate.luau", row)?;
    window.frame(state, vec![]);
    let replace = window.frame(state, vec![]).text("Replace")?;
    for pressed in [true, false] {
        let button = Event::PointerButton {
            pos: replace,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        window.frame(state, vec![Event::PointerMoved(replace), button]);
    }
    assert_eq!(script(state)?.as_deref(), Some("gate.luau"));
    state.undo_or_redo(false)?;
    assert_eq!(script(state)?.as_deref(), Some("door.luau"));

    // A model still goes both to a row and to the empty space.
    assert!(window.drop_asset(state, "crate.glb", row)?.framed_at(row));
    let entity = state.resolve(owner)?;
    assert_eq!(state.scene().children(entity).map(|c| c.0.len()), Some(1));

    state.play()?;
    let picture = window.drop_asset(state, "gate.luau", row)?;
    assert!(!picture.framed_at(row) && picture.says("Stop the game first"));
    assert_eq!(script(state)?.as_deref(), Some("door.luau"));
    Ok(())
}

#[test]
fn a_click_finds_water_but_things_go_to_its_bottom() -> Result<()> {
    let mut fixture = Fixture::new()?;
    let state = &mut fixture.state;
    state.create_entity(None, Some(Primitive::Cube))?;
    let cube = state.resolve(state.selected.context("a cube")?)?;
    state.create_water(Vec3::new(2.0, 1.0, 0.0))?;
    let uuid = state.selected.context("new water is selected")?;
    let water = state.resolve(uuid)?;
    let level = 1.0 + WATER_OVER_GROUND_M;
    let sample = state.scene().water_at(2.0, 0.0).context("water")?;
    assert!((sample.height - level).abs() <= Water::default().wave_height * 0.5);

    let eye = Vec3::new(2.0, 6.0, 0.0);
    let view = Mat4::look_to_rh(eye, Vec3::NEG_Y, Vec3::Z);
    let projection = Mat4::perspective_rh(1.0, 1.0, 0.1, 100.0);
    let ray = PickingRay::from_viewport(projection * view, Vec2::splat(0.5)).context("a ray")?;
    let to_level = eye.y - 0.1 - sample.height;
    // A mesh before the water, one behind it, and none at all.
    let before = Some((cube, to_level - 0.5));
    let behind = Some((cube, to_level + 2.0));
    assert_eq!(water_or_ground_hit(state, ray, before), before);
    for ground in [behind, None] {
        let (entity, distance) = water_or_ground_hit(state, ray, ground).context("water")?;
        assert_eq!(entity, water);
        assert!((distance - to_level).abs() < 0.01, "{distance}");
        assert_eq!(ground_hit(state, ray, ground), ground);
    }
    // The frame around the selection is as wide as the water.
    let bounds = state.selected_bounds()?.context("bounds of the water")?;
    assert_eq!((bounds.max() - bounds.min()).x, Water::default().size.x);
    assert_eq!(bounds.min().y, level);

    // Water cannot lie on a turned parent, and nothing is left of the attempt.
    let mut fixture = Fixture::new()?;
    let root = fixture.open_prefab()?;
    let count = fixture.state.scene().entity_count();
    assert!(fixture.state.create_water(Vec3::ZERO).is_err());
    assert_eq!(fixture.state.scene().entity_count(), count);
    assert_eq!(fixture.state.selected.unwrap_or(root), root);
    Ok(())
}
