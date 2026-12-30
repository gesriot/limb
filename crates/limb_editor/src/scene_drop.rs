//! Files of the project dropped on the scene: who takes which file, what it
//! becomes there and where it stands.

use std::path::PathBuf;

use anyhow::{Context, Result, ensure};
use egui::{Id, Modal, Rect, Ui};
use glam::Vec3;
use limb_assets::{AssetPath, AssetServer};
use limb_core::Aabb;
use limb_render::PickingRay;
use limb_scene::{
    AudioSource, Entity, Scene, SceneError, ScriptComponent, Tag, Transform, Uuid, Water,
};

use crate::{
    asset_browser::AssetKind,
    gizmo::{invert, parent_matrix},
    import::may_be_imported,
    placement::subtree_entities,
    prefab_editor,
    state::{EditorMode, EditorState},
    toolbar,
    undo::{EditorCommand, SubtreeSnapshot},
};

/// How far from the camera an object stands when nothing is under the cursor.
const NOTHING_HIT_M: f32 = 5.0;
/// How far the level of new water is above the ground under it.
const WATER_OVER_GROUND_M: f32 = 0.3;
/// Between the objects of one drop, which stand in a row.
const ROW_GAP_M: f32 = 0.25;
const SCRIPT: &str = "ScriptComponent";
const STOP_FIRST: &str = "Stop the game first: files go into the scene only in Edit.";
const NESTED: &str = "A prefab inside a prefab is not supported.";

/// Where a dragged file is held.
#[derive(Clone, Copy, Debug)]
pub(crate) enum DropPlace {
    Viewport,
    /// A row of Hierarchy, or the empty space below the rows.
    Hierarchy(Option<Uuid>),
}

/// What was let go over Viewport.
pub(crate) enum Dropped {
    Asset(AssetPath),
    /// Files from another program.
    Files(Vec<PathBuf>),
    /// Create chose new water for the middle of the picture.
    Water,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DropAnswer {
    Takes,
    /// Files of this kind do not go here.
    Ignores,
    /// They do, but not now.
    Refuses(&'static str),
}

impl DropAnswer {
    /// Mark the place that takes the file, or say what is in the way.
    pub(crate) fn show(self, ui: &Ui, area: Rect) {
        match self {
            Self::Takes => {
                ui.painter().rect_stroke(
                    area,
                    3.0,
                    ui.visuals().selection.stroke,
                    egui::StrokeKind::Inside,
                );
            }
            Self::Ignores => {}
            Self::Refuses(reason) => {
                egui::Tooltip::always_open(
                    ui.ctx().clone(),
                    ui.layer_id(),
                    Id::new("drop-refused"),
                    egui::PopupAnchor::Pointer,
                )
                .show(|ui| ui.label(reason));
            }
        }
    }
}

/// The nearer of a mesh and a terrain. Things stand on it, also under water.
pub(crate) fn ground_hit(
    state: &EditorState,
    ray: PickingRay,
    mesh: Option<(Entity, f32)>,
) -> Option<(Entity, f32)> {
    let limit = mesh.map_or(ray.max_distance(), |(_, distance)| distance);
    let terrain = state.scene().raycast_terrain(
        &state.assets,
        ray.point_at(0.0),
        ray.direction(),
        limit,
        |_| true,
    );
    if let Some(hit) = terrain
        && mesh.is_none_or(|(_, distance)| hit.distance < distance - 1e-5)
    {
        return Some((hit.entity, hit.distance));
    }
    mesh
}

/// What a click chooses: water, if there is nothing before it.
pub(crate) fn water_or_ground_hit(
    state: &EditorState,
    ray: PickingRay,
    ground: Option<(Entity, f32)>,
) -> Option<(Entity, f32)> {
    let limit = ground.map_or(ray.max_distance(), |(_, distance)| distance);
    let scene = state.scene();
    scene
        .raycast_water(ray.point_at(0.0), ray.direction(), limit)
        .or(ground)
}

/// The point under the cursor: on a mesh or a terrain, on the ground, or in
/// the air in front of the camera at `eye`.
pub(crate) fn drop_point(ray: PickingRay, eye: Vec3, hit: Option<f32>) -> Vec3 {
    let ground = || {
        let distance = -ray.point_at(0.0).y / ray.direction().y;
        // Ground beyond the picture is as good as none.
        (distance >= 0.0 && distance <= ray.max_distance()).then_some(distance)
    };
    match hit.or_else(ground) {
        Some(distance) => ray.point_at(distance),
        None => eye + ray.direction() * NOTHING_HIT_M,
    }
}

impl EditorState {
    pub(crate) fn drop_answer(&self, kind: AssetKind, place: DropPlace) -> DropAnswer {
        let edit = self.mode() == EditorMode::Edit;
        match (kind, place) {
            // A running game takes models in Hierarchy, like Create does.
            (AssetKind::Model, DropPlace::Hierarchy(_)) => DropAnswer::Takes,
            (AssetKind::Model | AssetKind::Audio, DropPlace::Viewport)
            | (AssetKind::Script, DropPlace::Hierarchy(Some(_)))
            | (AssetKind::Prefab, _)
                if !edit =>
            {
                DropAnswer::Refuses(STOP_FIRST)
            }
            (AssetKind::Model | AssetKind::Audio, DropPlace::Viewport)
            | (AssetKind::Script, DropPlace::Hierarchy(Some(_))) => DropAnswer::Takes,
            (AssetKind::Prefab, place) => {
                let inside = matches!(place, DropPlace::Hierarchy(Some(row))
                if self.scene().entity_by_uuid(row).is_some_and(|row| {
                    prefab_editor::is_inside_instance(self.scene(), row)
                }));
                if inside || self.open_prefab_root().is_some() {
                    DropAnswer::Refuses(NESTED)
                } else {
                    DropAnswer::Takes
                }
            }
            _ => DropAnswer::Ignores,
        }
    }

    /// The same for files from outside the project, which are copied first.
    pub(crate) fn files_answer(&self, files: &[PathBuf]) -> DropAnswer {
        if self.mode() != EditorMode::Edit {
            DropAnswer::Refuses(STOP_FIRST)
        } else if files.iter().any(|file| may_be_imported(file)) {
            DropAnswer::Takes
        } else {
            DropAnswer::Ignores
        }
    }

    /// Add new files of the project to the scene, all in one Undo step.
    /// `objects` are models and prefabs. The first one stands on `point`, or
    /// at the origin of `parent`, and the others beside it.
    pub(crate) fn add_files(
        &mut self,
        objects: &[AssetPath],
        parent: Option<Uuid>,
        point: Option<Vec3>,
        script: Option<(Uuid, AssetPath)>,
    ) -> Result<()> {
        let (before, mut staged) = self.staged_document()?;
        let parent = parent
            .or_else(|| self.open_prefab_root())
            .map(|parent| staged.entity_by_uuid(parent).context("the parent is gone"))
            .transpose()?;
        let mut added = Vec::with_capacity(objects.len());
        let mut row_end = None;
        for path in objects {
            let adding = || format!("adding {path} to the scene");
            let uuid = if AssetKind::of(self.assets.root(), path) == AssetKind::Prefab {
                self.stage_prefab(&mut staged, path, parent, point.unwrap_or_default())
                    .with_context(adding)?
            } else {
                let model = self.assets.load_gltf_scene(path).with_context(adding)?;
                let model = self
                    .assets
                    .gltf_scene(model)
                    .context("the loaded glTF blueprint is in the asset cache")?;
                let entity = staged.instantiate_blueprint(model)?;
                if let Some(parent) = parent {
                    staged.set_parent(entity, Some(parent))?;
                }
                let uuid = staged.uuid(entity).context("a new object has a UUID")?;
                if let Some(point) = point {
                    stand_on(&mut staged, &self.assets, uuid, point).with_context(adding)?;
                }
                uuid
            };
            let entity = staged
                .entity_by_uuid(uuid)
                .context("the new object is in the scene")?;
            let bounds = drawn_bounds(&mut staged, &self.assets, uuid)?;
            let origin = origin(&staged, entity)?.x;
            let (start, end) =
                bounds.map_or((origin, origin), |bounds| (bounds.min().x, bounds.max().x));
            let shift = row_end.map_or(0.0, |row_end: f32| row_end + ROW_GAP_M - start);
            if shift != 0.0 {
                move_by(&mut staged, entity, Vec3::ZERO, Vec3::X * shift).with_context(adding)?;
            }
            row_end = Some(end + shift);
            added.push(uuid);
        }
        if let Some((owner, path)) = script {
            let owner = staged
                .entity_by_uuid(owner)
                .context("the object for the script is gone")?;
            staged.set_script(owner, ScriptComponent::new(path.to_string()))?;
        }
        self.commit_staged(before, staged, None)?;
        if added.is_empty() {
            return Ok(());
        }
        self.set_selection(added)
    }

    /// A prefab has one root, so a new object of an open one belongs to it.
    pub(crate) fn open_prefab_root(&self) -> Option<Uuid> {
        self.scene_path()
            .filter(|path| prefab_editor::is_prefab(path))?;
        let root = self.scene().roots().first()?;
        self.scene().uuid(*root)
    }

    /// Put a file of the project at a point of the world: one Undo step.
    pub(crate) fn drop_in_viewport(&mut self, path: &AssetPath, point: Vec3) -> Result<()> {
        let kind = AssetKind::of(self.assets.root(), path);
        match self.drop_answer(kind, DropPlace::Viewport) {
            DropAnswer::Takes => {}
            DropAnswer::Ignores => anyhow::bail!("Viewport does not take {path}"),
            DropAnswer::Refuses(reason) => anyhow::bail!(reason),
        }
        match kind {
            AssetKind::Model => self.import_gltf(path, None, Some(point)),
            AssetKind::Prefab => self.instantiate_prefab(path, None, point),
            _ => self.create_sound(path, point),
        }
    }

    fn create_sound(&mut self, clip: &AssetPath, point: Vec3) -> Result<()> {
        let clip = clip.to_string();
        let file = clip.rsplit('/').next().unwrap_or(&clip);
        let name = file.rsplit_once('.').map_or(file, |(name, _)| name);
        self.create_at(name, point, |scene, entity| {
            scene.set_audio_source(
                entity,
                AudioSource {
                    clip: clip.clone(),
                    ..AudioSource::default()
                },
            )
        })
    }

    /// New water a little over a point of the ground, or it would not be seen.
    pub(crate) fn create_water(&mut self, ground: Vec3) -> Result<()> {
        ensure!(self.mode() == EditorMode::Edit, STOP_FIRST);
        let level = ground + Vec3::Y * WATER_OVER_GROUND_M;
        self.create_at("Water", level, |scene, entity| {
            scene.set_water(entity, Water::default())
        })
    }

    /// A new object with one component, whose origin is at a point of the world.
    fn create_at(
        &mut self,
        name: &str,
        point: Vec3,
        fill: impl FnOnce(&mut Scene, Entity) -> Result<(), SceneError>,
    ) -> Result<()> {
        self.finish_edit()?;
        let parent = self
            .open_prefab_root()
            .map(|root| self.resolve(root))
            .transpose()?;
        let uuid = Uuid::new_v4();
        let entity = self.scene_mut().spawn_with_uuid(uuid)?;
        let prepared = (|| {
            let scene = self.scene_mut();
            scene.set_tag(entity, Tag(name.to_owned()))?;
            fill(scene, entity)?;
            if let Some(parent) = parent {
                scene.set_parent(entity, Some(parent))?;
            }
            let from = origin(scene, entity)?;
            move_by(scene, entity, from, point)?;
            SubtreeSnapshot::capture(self.scene(), &self.assets, &self.components, uuid)
        })();
        let subtree = match prepared {
            Ok(subtree) => subtree,
            Err(error) => {
                self.scene_mut().despawn_recursive(entity)?;
                return Err(error);
            }
        };
        self.push(EditorCommand::CreateEntity { subtree });
        self.set_selection(vec![uuid])
    }

    /// Give an object its script. It has room for one: ask before another
    /// script goes.
    pub(crate) fn attach_script(&mut self, owner: Uuid, path: &AssetPath) -> Result<()> {
        ensure!(self.mode() == EditorMode::Edit, STOP_FIRST);
        let current = self.script_of(owner)?;
        if current == path.to_string() {
            return Ok(());
        }
        if current.is_empty() {
            return self.replace_script(owner, path);
        }
        self.queue_document(toolbar::Action::ReplaceScript {
            owner,
            path: path.clone(),
        });
        Ok(())
    }

    /// The script of an object, or nothing.
    pub(crate) fn script_of(&self, owner: Uuid) -> Result<String> {
        let entity = self.resolve(owner)?;
        let script = self.scene().component::<ScriptComponent>(entity);
        Ok(script.map(|script| script.path.clone()).unwrap_or_default())
    }

    /// One Undo step, which also brings the old script and its properties back.
    pub(crate) fn replace_script(&mut self, owner: Uuid, path: &AssetPath) -> Result<()> {
        ensure!(self.mode() == EditorMode::Edit, STOP_FIRST);
        self.finish_edit()?;
        let entity = self.resolve(owner)?;
        let had_script = self.scene().component::<ScriptComponent>(entity).is_some();
        if had_script {
            self.begin_edit(owner, SCRIPT)?;
        }
        self.scene_mut()
            .set_script(entity, ScriptComponent::new(path.to_string()))?;
        if had_script {
            return self.finish_edit();
        }
        let value = self
            .serialize(owner, SCRIPT)?
            .context("the new script must be serializable")?;
        self.push(EditorCommand::AddComponent {
            entity: owner,
            component: SCRIPT,
            value,
        });
        Ok(())
    }
}

/// Stand an object on a point: the middle of its bottom comes there.
pub(crate) fn stand_on(
    scene: &mut Scene,
    assets: &AssetServer,
    uuid: Uuid,
    point: Vec3,
) -> Result<()> {
    let entity = scene
        .entity_by_uuid(uuid)
        .context("the new object is in the scene")?;
    let from = match drawn_bounds(scene, assets, uuid)? {
        Some(bounds) => bounds.center().with_y(bounds.min().y),
        // Nothing to see in it: its origin comes to the point.
        None => origin(scene, entity)?,
    };
    move_by(scene, entity, from, point)
}

fn origin(scene: &Scene, entity: Entity) -> Result<Vec3> {
    let local = local_transform(scene, entity)?;
    Ok(parent_matrix(scene, entity)?.transform_point3(local.position))
}

/// Move an object so that one point of the world comes to another.
fn move_by(scene: &mut Scene, entity: Entity, from: Vec3, to: Vec3) -> Result<()> {
    let local = local_transform(scene, entity)?;
    let world_to_parent = invert(parent_matrix(scene, entity)?)
        .context("the parent has a zero scale, so nothing can be placed in it")?;
    let position = local.position + world_to_parent.transform_vector3(to - from);
    ensure!(position.is_finite(), "the place is too far away");
    scene.set_transform(entity, Transform { position, ..local })?;
    Ok(())
}

fn local_transform(scene: &Scene, entity: Entity) -> Result<Transform> {
    Ok(*scene
        .component::<Transform>(entity)
        .context("a live object has a transform")?)
}

/// The box around everything an object shows. A skinned mesh is where its pose
/// puts it: neither its node nor its box in the file tells that.
pub(crate) fn drawn_bounds(
    scene: &mut Scene,
    assets: &AssetServer,
    root: Uuid,
) -> Result<Option<Aabb>> {
    scene.propagate_transforms();
    scene.update_animation_poses(assets, 0.0, false);
    let members = subtree_entities(scene, &[root])?;
    let mut points = Vec::new();
    scene.visit_indexed_render_meshes(|entity, world, component| {
        if !members.contains(&entity) {
            return;
        }
        let Some(mesh) = assets.mesh(component.mesh) else {
            return;
        };
        let pose = scene.render_skin_pose(entity);
        let palette = pose.as_ref().map_or(&[][..], |pose| pose.palette());
        let skin = assets
            .mesh_skin_vertices(component.mesh)
            .filter(|_| !palette.is_empty());
        let first = points.len();
        points.extend(mesh.positions().iter().enumerate().map(|(index, &point)| {
            let Some(vertex) = skin.and_then(|skin| skin.get(index)) else {
                return world.0.transform_point3(point);
            };
            let posed: Vec3 = vertex
                .joints
                .iter()
                .zip(vertex.weights)
                .filter_map(|(&joint, weight)| {
                    let joint = palette.get(usize::from(joint))?;
                    Some(joint.transform_point3(point) * weight)
                })
                .sum();
            world.0.transform_point3(posed)
        }));
        // Only the box matters: two corners stand for the whole mesh.
        if let Some(bounds) = Aabb::from_points(&points[first..]) {
            points.truncate(first);
            points.extend([bounds.min(), bounds.max()]);
        } else {
            points.truncate(first);
        }
    });
    Ok(Aabb::from_points(&points))
}

/// Ask before another script takes the place of the present one. Returns the
/// answer once there is one.
pub(crate) fn ask_about_script(
    ctx: &egui::Context,
    state: &EditorState,
    owner: Uuid,
    path: &AssetPath,
) -> Option<bool> {
    let Ok(entity) = state.resolve(owner) else {
        return Some(false);
    };
    let scene = state.scene();
    let name = scene
        .component::<Tag>(entity)
        .map_or_else(|| "This object".to_owned(), |tag| tag.0.clone());
    let current = scene
        .component::<ScriptComponent>(entity)
        .map(|script| script.path.clone())
        .unwrap_or_default();
    let response = Modal::new(Id::new("replace-script")).show(ctx, |ui| {
        ui.heading("Replace the script?");
        ui.label(format!("{name} already has {current}."));
        ui.label(format!("An object has one script. The new one is {path}."));
        ui.weak("The values of the old script's properties go with it. Undo brings them back.");
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            let cancel = ui.button("Cancel");
            // Enter answers with the harmless choice.
            if ui.memory(|memory| memory.focused().is_none()) {
                cancel.request_focus();
            }
            (cancel.clicked(), ui.button("Replace").clicked())
        })
        .inner
    });
    let (cancel, replace) = response.inner;
    if replace {
        Some(true)
    } else {
        (cancel || response.should_close()).then_some(false)
    }
}

#[cfg(test)]
mod tests;
