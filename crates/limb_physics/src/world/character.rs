use glam::{Vec2, Vec3};
use limb_scene::{
    CharacterController, CharacterMotion, Entity, PhysicsTeleport, PreviousTransform, Scene,
    Transform, WaterBody,
};
use rapier3d::{
    control::{CharacterAutostep, CharacterLength, KinematicCharacterController},
    na::Isometry3,
    prelude::*,
};

use super::{ColliderIdentity, PhysicsWorld, Warning};
use crate::conversion::{from_vector, vector};

/// The capsule stays this far from contacts. A fixed, small distance avoids
/// changes in foot height when an author adjusts the capsule dimensions.
const CONTACT_GAP: f32 = 0.01;
/// Swimming begins in water over `CharacterController::SWIM_DEPTH` of the
/// height and ends in shallower water than this, so that small waves do not
/// change the state back and forth.
const STAND_DEPTH: f32 = 0.65;
/// The part of a swimmer at the surface that is in the water.
const FLOAT_DEPTH: f32 = 0.85;
/// This near to its place at the surface, a swimmer rises to it, in meters.
const SURFACE_REACH: f32 = 0.7;
/// A jump out of the water lifts the feet this far above the surface.
const LEAP_HEIGHT: f32 = 0.6;
/// How soon a swimmer takes the wanted speed, per second. It also stops a fall
/// into the water.
const WATER_DRAG: f32 = 12.0;

pub(super) struct CharacterState {
    config: CharacterController,
    collider: ColliderHandle,
    position: Vec3,
    motion: CharacterMotion,
    pending_jump: Option<f32>,
    epoch: u64,
}

impl PhysicsWorld {
    pub(super) fn sync_characters(&mut self, scene: &mut Scene) {
        self.character_order.clear();
        // Copy UUIDs only for characters; the iteration order must not depend
        // on hash-map seeding, including when restoring a saved world.
        scene.visit_character_controllers(|entity, _, has_parent| {
            if !has_parent && let Some(uuid) = scene.uuid(entity) {
                self.character_order.push((uuid, entity));
            }
        });
        self.character_order.sort_unstable_by_key(|(uuid, _)| *uuid);
        scene.visit_character_controllers_mut(
            |entity, config, transform, previous, teleport, _, has_parent| {
                if has_parent {
                    self.warn_once(
                        entity,
                        Warning::NonrootCharacter,
                        "CharacterController on a nonroot entity is ignored",
                    );
                } else {
                    self.sync_character(entity, *config, *transform, previous, teleport);
                }
            },
        );
        self.characters.retain(|_, state| {
            if state.epoch == self.epoch {
                return true;
            }
            self.colliders
                .remove(state.collider, &mut self.islands, &mut self.bodies, true);
            self.retired_colliders.push(state.collider);
            false
        });
    }

    fn sync_character(
        &mut self,
        entity: Entity,
        config: CharacterController,
        transform: Transform,
        previous: &mut PreviousTransform,
        teleport: &mut PhysicsTeleport,
    ) {
        if !transform.position.is_finite() {
            self.warn_once(
                entity,
                Warning::InvalidPose,
                "Non-finite character position is ignored",
            );
            return;
        }
        if let Some(state) = self.characters.get_mut(&entity) {
            if let Some(collider) = self.colliders.get_mut(state.collider) {
                if state.config.height != config.height || state.config.radius != config.radius {
                    collider.set_shape(capsule(config));
                }
                if state.position != transform.position {
                    collider.set_position(character_pose(transform.position));
                    state.position = transform.position;
                }
            }
            state.config = config;
            state.epoch = self.epoch;
            if teleport.0 {
                state.motion.vertical_velocity = 0.0;
                state.motion.grounded = false;
                state.motion.swimming = false;
                state.pending_jump = None;
            }
        } else {
            // Rust controls the capsule's movement and forces. A real collider
            // participates in queries and trigger events but has no solver
            // constraints, which would also push objects with unbounded force.
            let collider = self.colliders.insert(
                ColliderBuilder::new(capsule(config))
                    .position(character_pose(transform.position))
                    .solver_groups(InteractionGroups::none())
                    .active_collision_types(ActiveCollisionTypes::all())
                    .active_events(ActiveEvents::COLLISION_EVENTS)
                    .build(),
            );
            let uuid = self
                .character_order
                .iter()
                .find(|(_, candidate)| *candidate == entity)
                .expect("a root character from this scene has a collected UUID")
                .0;
            self.collider_entities
                .insert(collider, ColliderIdentity { entity, uuid });
            self.characters.insert(
                entity,
                CharacterState {
                    config,
                    collider,
                    position: transform.position,
                    motion: CharacterMotion::default(),
                    pending_jump: None,
                    epoch: self.epoch,
                },
            );
        }
        if teleport.0 {
            previous.0 = transform;
            teleport.0 = false;
        }
    }

    /// Called after stepping the rigid bodies, so Rapier's query BVH includes
    /// this step's newly created and moved obstacles. Push impulses take effect
    /// in the next rigid-body solve. All capsules are queried at the start-of-step
    /// capsule positions, then all results are published together.
    pub(super) fn step_characters(&mut self) {
        let dt = self.integration.dt;
        for &(_, entity) in &self.character_order {
            let Some(character) = self.characters.get_mut(&entity) else {
                continue;
            };
            let jump = character.pending_jump.take();
            let water = Surrounding::new(&self.waters, character.position, character.config);
            let velocity = vertical_step(&mut character.motion, character.config, water, jump, dt);
            let [x, z] = character.motion.horizontal_velocity;
            let desired = Vec3::new(x, velocity, z) * dt;
            if !desired.is_finite() {
                character.motion = CharacterMotion::default();
                continue;
            }

            let Some(shape) = self
                .colliders
                .get(character.collider)
                .map(|col| col.shape())
            else {
                continue;
            };
            self.character_pushes.clear();
            let config = character.config;
            let queries = self.broad_phase.as_query_pipeline(
                self.narrow_phase.query_dispatcher(),
                &self.bodies,
                &self.colliders,
                QueryFilter::default()
                    .exclude_sensors()
                    .exclude_collider(character.collider),
            );
            let mut hit_ceiling = false;
            let swimming = character.motion.swimming;
            let movement = controller(config, swimming).move_shape(
                dt,
                &queries,
                shape,
                &character_pose(character.position),
                vector(desired),
                |contact| {
                    let normal = from_vector(&contact.hit.normal1);
                    hit_ceiling |= normal.y < -0.25;
                    if config.push_force <= 0.0 {
                        return;
                    }
                    let Some(body) = self
                        .colliders
                        .get(contact.handle)
                        .and_then(Collider::parent)
                    else {
                        return;
                    };
                    if !self.bodies.get(body).is_some_and(RigidBody::is_dynamic)
                        || self
                            .character_pushes
                            .iter()
                            .any(|&(pushed, _)| pushed == body)
                    {
                        return;
                    }
                    // Push in the horizontal contact direction only, not from
                    // standing on or brushing a body's floor/ceiling.
                    if let Some(direction) = Vec3::new(-normal.x, 0.0, -normal.z).try_normalize()
                        && normal.y.abs() < 0.5
                        && direction.dot(Vec3::new(x, 0.0, z)) > 0.001
                    {
                        self.character_pushes.push((body, direction));
                    }
                },
            );
            let new_position = character.position + from_vector(&movement.translation);
            if !new_position.is_finite() {
                character.motion = CharacterMotion::default();
                continue;
            }
            character.position = new_position;
            // Upward jumps must leave the floor even if the initial cast is
            // within the skin and reports a nearby floor contact.
            let landed = movement.grounded && velocity <= 0.0;
            character.motion.grounded = landed && !swimming;
            character.motion.vertical_velocity = if landed || (velocity > 0.0 && hit_ceiling) {
                0.0
            } else {
                velocity
            };

            let magnitude = config.push_force * dt / self.character_pushes.len().max(1) as f32;
            for &(handle, direction) in &self.character_pushes {
                if let Some(body) = self.bodies.get_mut(handle)
                    && (from_vector(body.linvel()) + direction * (magnitude / body.mass()))
                        .is_finite()
                {
                    body.apply_impulse(vector(direction * magnitude), true);
                }
            }
        }
        for &(_, entity) in &self.character_order {
            if let Some(character) = self.characters.get(&entity)
                && let Some(collider) = self.colliders.get_mut(character.collider)
            {
                collider.set_position(character_pose(character.position));
            }
        }
    }

    pub(super) fn sync_characters_out(&self, scene: &mut Scene) {
        scene.visit_character_controllers_mut(|entity, _, transform, _, _, dirty, has_parent| {
            if !has_parent
                && let Some(character) = self.characters.get(&entity)
                && transform.position != character.position
            {
                transform.position = character.position;
                dirty.0 = true;
            }
        });
    }

    /// Set the horizontal velocity target in m/s. It persists until changed.
    pub fn set_character_move_velocity(&mut self, entity: Entity, velocity: Vec2) -> bool {
        let Some(state) = self.characters.get_mut(&entity) else {
            return false;
        };
        if !velocity.is_finite() {
            return false;
        }
        state.motion.horizontal_velocity = velocity.to_array();
        true
    }

    /// Set the vertical velocity target of a swimmer in m/s. It persists until
    /// changed and has no effect out of the water. At zero a swimmer keeps its
    /// depth, except that near the surface it rises to it.
    pub fn set_character_swim_velocity(&mut self, entity: Entity, velocity: f32) -> bool {
        let Some(state) = self.characters.get_mut(&entity) else {
            return false;
        };
        if !velocity.is_finite() {
            return false;
        }
        state.motion.swim_velocity = velocity;
        true
    }

    /// Request one jump at the next fixed boundary, from the ground or from the
    /// surface of deep water; ignored while airborne and under water.
    pub fn jump_character(&mut self, entity: Entity, speed: f32) -> bool {
        let Some(state) = self.characters.get_mut(&entity) else {
            return false;
        };
        let can_jump = state.motion.grounded || state.motion.swimming;
        if !speed.is_finite() || speed <= 0.0 || !can_jump {
            return false;
        }
        state.pending_jump = Some(speed);
        true
    }

    pub fn character_motion(&self, entity: Entity) -> Option<CharacterMotion> {
        Some(self.characters.get(&entity)?.motion)
    }

    pub fn restore_character_motion(&mut self, entity: Entity, motion: CharacterMotion) -> bool {
        let Some(state) = self.characters.get_mut(&entity) else {
            return false;
        };
        if !motion.is_finite() {
            return false;
        }
        state.motion = motion;
        true
    }
}

/// The water around a character.
#[derive(Clone, Copy)]
struct Surrounding {
    /// Meters over the feet.
    depth: f32,
    /// From the capsule up to its place at the surface.
    below: f32,
    /// The speed at which the surface rises.
    rise: f32,
}

impl Surrounding {
    fn new(waters: &[WaterBody], position: Vec3, config: CharacterController) -> Self {
        let mut around = Self {
            depth: 0.0,
            below: 0.0,
            rise: 0.0,
        };
        let feet = position - Vec3::Y * (config.height * 0.5);
        for body in waters {
            let depth = body.depth_over(feet, config.height);
            if depth > around.depth
                && let Some(surface) = body.sample(feet.x, feet.z)
            {
                around = Self {
                    depth,
                    below: surface.height - FLOAT_DEPTH * config.height - feet.y,
                    rise: surface.rise,
                };
            }
        }
        around
    }
}

/// The vertical velocity of one step; it also begins and ends the swimming.
fn vertical_step(
    motion: &mut CharacterMotion,
    config: CharacterController,
    water: Surrounding,
    jump: Option<f32>,
    dt: f32,
) -> f32 {
    let velocity = motion.vertical_velocity;
    motion.swimming = if motion.swimming {
        water.depth > config.height * STAND_DEPTH
    } else {
        // Who rises has just jumped out.
        water.depth > config.height * CharacterController::SWIM_DEPTH && velocity <= 0.0
    };
    if !motion.swimming {
        let velocity = jump.filter(|_| motion.grounded).unwrap_or(velocity);
        // On the way out of the water, it still carries the part that is in it.
        let carried = if velocity > 0.0 {
            (water.depth / (config.height * FLOAT_DEPTH)).min(1.0)
        } else {
            0.0
        };
        return velocity - config.gravity * (1.0 - carried) * dt;
    }
    let at_surface = water.below < SURFACE_REACH;
    if let Some(speed) = jump
        && at_surface
    {
        motion.swimming = false;
        let climb = config.height * FLOAT_DEPTH * 0.5 + LEAP_HEIGHT;
        return speed.max((2.0 * config.gravity * climb).sqrt());
    }
    let to_surface = water.rise + (water.below * 4.0).clamp(-1.5, 1.5);
    let wanted = if at_surface && motion.swim_velocity >= 0.0 {
        to_surface
    } else {
        motion.swim_velocity.min(to_surface)
    };
    velocity + (wanted - velocity) * (1.0 - (-WATER_DRAG * dt).exp())
}

fn capsule(config: CharacterController) -> SharedShape {
    SharedShape::capsule_y(config.capsule_half_height(), config.radius)
}

fn character_pose(position: Vec3) -> Isometry3<f32> {
    Isometry3::translation(position.x, position.y, position.z)
}

fn controller(config: CharacterController, swimming: bool) -> KinematicCharacterController {
    KinematicCharacterController {
        offset: CharacterLength::Absolute(CONTACT_GAP),
        autostep: (config.step_height > 0.0).then_some(CharacterAutostep {
            max_height: CharacterLength::Absolute(config.step_height),
            min_width: CharacterLength::Absolute(config.radius),
            include_dynamic_bodies: false,
        }),
        max_slope_climb_angle: config.max_slope_angle,
        min_slope_slide_angle: config.max_slope_angle,
        snap_to_ground: (config.snap_to_ground > 0.0 && !swimming)
            .then_some(CharacterLength::Absolute(config.snap_to_ground)),
        ..Default::default()
    }
}

#[cfg(test)]
mod tests;
