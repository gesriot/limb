//! What the water of a scene does to dynamic bodies.

use glam::{Quat, Vec2, Vec3};
use limb_assets::AssetServer;
use limb_scene::{BakedColliderShape, RigidBodyKind, WaterBody};

use super::{GRAVITY, PhysicsWorld};
use crate::conversion::{from_pose, from_vector, vector};

/// Kilograms in a cubic meter.
const DENSITY: f32 = 1000.0;
/// Water lifts nothing with more than this many times its weight. Masses are
/// often left at one kilogram, and a large crate of such a mass would be shot
/// into the air or shake.
const MAX_LIFT: f32 = 4.0;
/// How soon a body takes the speed of the water around it, per second.
const DRAG: f32 = 3.0;
/// A body in the water may fall asleep only if it is slower, in m/s and rad/s.
/// The usual limits are too high: a body that sinks slowly would stop halfway.
const STILL: f32 = 0.02;
/// A sleeping body wakes when the water lifts it differently by this, in m/s².
const LEVEL_CHANGE: f32 = 0.1;

/// The space that a body takes in the water, as a few equal parts.
#[derive(Clone, Copy)]
pub(super) struct Hull {
    kind: HullKind,
    volume: f32,
    /// Of the box around it, relative to the body.
    center: Vec3,
    half: Vec3,
}

#[derive(Clone, Copy)]
enum HullKind {
    Box,
    Capsule,
    Ball,
}

impl Hull {
    pub(super) fn new(shape: BakedColliderShape, assets: &AssetServer) -> Option<Self> {
        use std::f32::consts::PI;
        let (kind, volume, center, half) = match shape {
            BakedColliderShape::Cuboid { half_extents: half } => (
                HullKind::Box,
                half.element_product() * 8.0,
                Vec3::ZERO,
                half,
            ),
            BakedColliderShape::Ball { radius } => (
                HullKind::Ball,
                PI * radius.powi(3) * 4.0 / 3.0,
                Vec3::ZERO,
                Vec3::splat(radius),
            ),
            BakedColliderShape::Capsule {
                half_height,
                radius,
            } => (
                HullKind::Capsule,
                PI * radius.powi(2) * (half_height * 2.0 + radius * 4.0 / 3.0),
                Vec3::ZERO,
                Vec3::new(radius, half_height + radius, radius),
            ),
            BakedColliderShape::TriMesh { mesh, scale } => {
                let bounds = assets.mesh(mesh)?.bounds();
                let half = bounds.half_extents() * scale;
                (
                    HullKind::Box,
                    half.element_product() * 8.0,
                    bounds.center() * scale,
                    half,
                )
            }
        };
        (volume.is_finite() && center.is_finite()).then_some(Self {
            kind,
            volume,
            center,
            half,
        })
    }

    fn parts(&self) -> usize {
        match self.kind {
            HullKind::Box => 8,
            HullKind::Capsule => 4,
            HullKind::Ball => 1,
        }
    }

    fn part(&self, index: usize) -> Vec3 {
        let side = |bit: usize| if index & bit == 0 { -0.5 } else { 0.5 };
        self.center
            + match self.kind {
                HullKind::Box => Vec3::new(side(1), side(2), side(4)) * self.half,
                HullKind::Capsule => Vec3::Y * self.half.y * (index as f32 * 0.5 - 0.75),
                HullKind::Ball => Vec3::ZERO,
            }
    }

    /// From the middle of a part to its highest point.
    fn part_height(&self, rotation: Quat) -> f32 {
        // How far each axis of the body reaches up.
        let up = (rotation.inverse() * Vec3::Y).abs();
        let height = match self.kind {
            HullKind::Box => up.dot(self.half) * 0.5,
            HullKind::Capsule => {
                up.y * self.half.y * 0.25 + (up.x * up.x + up.z * up.z).sqrt() * self.half.x
            }
            HullKind::Ball => self.half.x,
        };
        height.max(1e-4)
    }
}

/// What the water around a body does to it.
#[derive(Clone, Copy, Default)]
struct Effect {
    /// The part of the body in the water, from 0 to 1.
    wet: f32,
    /// The velocity of that water.
    current: Vec3,
    /// Acceleration upward, in m/s².
    lift: f32,
    /// Around the middle of the body, for each kilogram.
    torque: Vec3,
}

fn effect(waters: &[WaterBody], hull: Hull, mass: f32, position: Vec3, rotation: Quat) -> Effect {
    let mut effect = Effect::default();
    let reach = hull.center.length() + hull.half.length();
    let near = |body: &&WaterBody| {
        let away = (Vec2::new(position.x, position.z) - Vec2::new(body.origin.x, body.origin.z))
            .abs()
            - body.water.size * 0.5;
        away.max_element() < reach
            && position.y - reach < body.origin.y + body.water.wave_height * 0.5
            && position.y + reach > body.bottom()
    };
    if waters.iter().find(near).is_none() {
        return effect;
    }
    let share = 1.0 / hull.parts() as f32;
    let buoyancy = GRAVITY * (DENSITY * hull.volume / mass).min(MAX_LIFT) * share;
    let half = hull.part_height(rotation);
    for index in 0..hull.parts() {
        let arm = rotation * hull.part(index);
        let at = position + arm;
        let mut wet = 0.0;
        let mut current = Vec3::ZERO;
        for body in waters.iter().filter(near) {
            let Some(surface) = body.sample(at.x, at.z) else {
                continue;
            };
            let covered = surface.height.min(at.y + half) - body.bottom().max(at.y - half);
            let covered = (covered / (2.0 * half)).clamp(0.0, 1.0);
            if covered > wet {
                wet = covered;
                // Below the surface the water hardly moves up and down.
                let rise = surface.rise * (1.0 - covered);
                current = Vec3::new(body.water.flow.x, rise, body.water.flow.y);
            }
        }
        effect.wet += wet * share;
        effect.current += current * wet * share;
        effect.lift += buoyancy * wet;
        effect.torque += arm.cross(Vec3::Y * buoyancy * wet);
    }
    if effect.wet > 0.0 {
        effect.current /= effect.wet;
    }
    effect
}

impl PhysicsWorld {
    /// Called before the rigid bodies are stepped.
    pub(super) fn apply_water(&mut self) {
        for state in self.body_states.values_mut() {
            if state.config.kind != RigidBodyKind::Dynamic {
                continue;
            }
            let Some(body) = self.bodies.get(state.handle) else {
                continue;
            };
            let mass = state.config.mass;
            let (position, rotation) = from_pose(body.position());
            let effect = state.hull.map_or_else(Effect::default, |hull| {
                effect(&self.waters, hull, mass, position, rotation)
            });
            let dry = effect.lift == 0.0 && state.lift == 0.0;
            if dry || (body.is_sleeping() && (effect.lift - state.lift).abs() < LEVEL_CHANGE) {
                continue;
            }
            let (linear, angular) = (from_vector(body.linvel()), from_vector(body.angvel()));
            let Some(body) = self.bodies.get_mut(state.handle) else {
                continue;
            };
            if body.is_sleeping() || linear.length().max(angular.length()) > STILL {
                body.wake_up(true);
            }
            state.lift = effect.lift;
            // Forces stay until they are taken back.
            body.reset_forces(false);
            body.reset_torques(false);
            body.add_force(vector(Vec3::Y * effect.lift * mass), false);
            body.add_torque(vector(effect.torque * mass), false);
            // The more water a body pushes aside for its weight, the more it is held.
            let drag = DRAG * effect.wet.max(effect.lift / GRAVITY);
            let rest = (-drag * self.integration.dt).exp();
            body.set_linvel(
                vector(effect.current + (linear - effect.current) * rest),
                false,
            );
            body.set_angvel(vector(angular * rest), false);
        }
    }
}

#[cfg(test)]
mod tests;
