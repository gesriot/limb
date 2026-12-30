//! Water with a wavy surface. Its shape is a formula of world X and Z and of
//! the time of the scene, the same one for the picture, scripts and physics.

use std::{f64::consts::TAU, ops::RangeInclusive};

use glam::{DVec2, Vec2, Vec3, Vec3Swizzles};
use serde::{Deserialize, Serialize};

use crate::{Entity, Scene, SceneError};

const GRAVITY: f64 = 9.81;
/// The number of sines in one surface.
pub const WAVES: usize = 4;
/// Of each sine: its length and its height as parts of the authored ones, its
/// turn from the authored direction in degrees, and its shift in radians. The
/// heights add up to one, so that the surface stays within `wave_height`.
const SINES: [[f64; 4]; WAVES] = [
    [1.0, 0.48, 0.0, 0.0],
    [0.67, 0.27, 24.0, 1.7],
    [0.47, 0.15, -37.0, 4.1],
    [0.31, 0.10, 58.0, 2.6],
];

/// A rectangle of water around the origin of its entity, whose height is the
/// level of the calm water. Like terrain it can only be moved.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Water {
    /// Meters along X and Z.
    pub size: Vec2,
    /// How far the water reaches down from its level, in meters.
    pub depth: f32,
    /// Linear color of deep water in white light.
    pub color: Vec3,
    /// How far one sees through the water, in meters.
    pub clarity: f32,
    /// Meters from the lowest to the highest point of the surface.
    pub wave_height: f32,
    /// Meters from crest to crest of the longest wave.
    pub wave_length: f32,
    /// Where the waves go: 0 is -Z and 90 is +X, in degrees.
    pub wave_direction: f32,
    /// How strong the small ripples are that only the light shows.
    pub ripples: f32,
    /// Width of the foam along the shore in meters, or 0 for none.
    pub foam: f32,
    /// Speed of the current along X and Z, in m/s.
    pub flow: Vec2,
}

impl Default for Water {
    fn default() -> Self {
        Self {
            size: Vec2::splat(20.0),
            depth: 5.0,
            color: Vec3::new(0.02, 0.08, 0.09),
            clarity: 4.0,
            wave_height: 0.1,
            wave_length: 5.0,
            wave_direction: 0.0,
            ripples: 0.5,
            foam: 0.4,
            flow: Vec2::ZERO,
        }
    }
}

impl Water {
    pub const SIZE_RANGE: RangeInclusive<f32> = 0.1..=4096.0;
    pub const DEPTH_RANGE: RangeInclusive<f32> = 0.05..=1000.0;
    pub const COLOR_RANGE: RangeInclusive<f32> = 0.0..=1.0;
    pub const CLARITY_RANGE: RangeInclusive<f32> = 0.05..=200.0;
    pub const WAVE_HEIGHT_RANGE: RangeInclusive<f32> = 0.0..=10.0;
    pub const WAVE_LENGTH_RANGE: RangeInclusive<f32> = 0.5..=500.0;
    pub const WAVE_DIRECTION_RANGE: RangeInclusive<f32> = -360.0..=360.0;
    pub const RIPPLES_RANGE: RangeInclusive<f32> = 0.0..=1.0;
    pub const FOAM_RANGE: RangeInclusive<f32> = 0.0..=10.0;
    pub const FLOW_RANGE: RangeInclusive<f32> = -10.0..=10.0;

    pub(crate) fn validate(&self) -> Result<(), SceneError> {
        for (field, value, range) in [
            ("size.x", self.size.x, Self::SIZE_RANGE),
            ("size.z", self.size.y, Self::SIZE_RANGE),
            ("depth", self.depth, Self::DEPTH_RANGE),
            ("color.r", self.color.x, Self::COLOR_RANGE),
            ("color.g", self.color.y, Self::COLOR_RANGE),
            ("color.b", self.color.z, Self::COLOR_RANGE),
            ("clarity", self.clarity, Self::CLARITY_RANGE),
            ("wave_height", self.wave_height, Self::WAVE_HEIGHT_RANGE),
            ("wave_length", self.wave_length, Self::WAVE_LENGTH_RANGE),
            (
                "wave_direction",
                self.wave_direction,
                Self::WAVE_DIRECTION_RANGE,
            ),
            ("ripples", self.ripples, Self::RIPPLES_RANGE),
            ("foam", self.foam, Self::FOAM_RANGE),
            ("flow.x", self.flow.x, Self::FLOW_RANGE),
            ("flow.z", self.flow.y, Self::FLOW_RANGE),
        ] {
            // NaN is in no range.
            if !range.contains(&value) {
                return Err(SceneError::InvalidWater {
                    field,
                    value,
                    range,
                });
            }
        }
        Ok(())
    }

    /// The waves around a point of the world. Their phases are reduced in
    /// double precision, so they are as smooth far away and after days.
    pub fn waves_at(&self, point: DVec2, time: f64) -> Waves {
        if self.wave_height <= 0.0 {
            return Waves::default();
        }
        Waves(SINES.map(|[length, height, turn, shift]| {
            let number = TAU / (f64::from(self.wave_length) * length);
            // As on deep water: long waves are faster than short ones.
            let speed = (GRAVITY * number).sqrt();
            let (sin, cos) = (f64::from(self.wave_direction) + turn)
                .to_radians()
                .sin_cos();
            let vector = DVec2::new(sin, -cos) * number;
            let phase = vector.dot(point) - speed * time + shift;
            Wave {
                vector: vector.as_vec2(),
                phase: phase.rem_euclid(TAU) as f32,
                amplitude: (f64::from(self.wave_height) * 0.5 * height) as f32,
                speed: speed as f32,
            }
        }))
    }
}

/// One sine: `amplitude * sin(dot(vector, offset) + phase)`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Wave {
    /// Radians per meter along X and Z.
    pub vector: Vec2,
    pub phase: f32,
    pub amplitude: f32,
    /// Radians per second.
    pub speed: f32,
}

/// The surface around one point at one moment. Offsets are meters from it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Waves(pub [Wave; WAVES]);

impl Waves {
    /// Meters above the calm level.
    pub fn height(&self, offset: Vec2) -> f32 {
        let height = |wave: &Wave| wave.amplitude * (wave.vector.dot(offset) + wave.phase).sin();
        self.0.iter().map(height).sum()
    }

    /// How much the surface rises per meter along X and Z.
    pub fn slope(&self, offset: Vec2) -> Vec2 {
        let slope = |wave: &Wave| {
            wave.vector * wave.amplitude * (wave.vector.dot(offset) + wave.phase).cos()
        };
        self.0.iter().map(slope).sum()
    }

    /// The speed at which the surface rises, in m/s.
    pub fn rise(&self, offset: Vec2) -> f32 {
        let rise = |wave: &Wave| {
            -wave.speed * wave.amplitude * (wave.vector.dot(offset) + wave.phase).cos()
        };
        self.0.iter().map(rise).sum()
    }
}

/// Water at its place in the world at one moment.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WaterBody {
    pub entity: Entity,
    pub water: Water,
    pub origin: Vec3,
    pub time: f64,
}

/// The surface of the water over a point.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WaterSample {
    pub height: f32,
    pub normal: Vec3,
    /// The speed at which the surface rises, in m/s.
    pub rise: f32,
}

impl WaterBody {
    pub fn covers(&self, x: f32, z: f32) -> bool {
        let offset = (Vec2::new(x, z) - self.origin.xz()).abs();
        offset.cmple(self.water.size * 0.5).all()
    }

    /// The bottom of the water: what is below stays dry.
    pub fn bottom(&self) -> f32 {
        self.origin.y - self.water.depth
    }

    pub fn waves_at(&self, x: f32, z: f32) -> Waves {
        self.water
            .waves_at(DVec2::new(x.into(), z.into()), self.time)
    }

    pub fn sample(&self, x: f32, z: f32) -> Option<WaterSample> {
        if !self.covers(x, z) {
            return None;
        }
        let waves = self.waves_at(x, z);
        let slope = waves.slope(Vec2::ZERO);
        Some(WaterSample {
            height: self.origin.y + waves.height(Vec2::ZERO),
            normal: Vec3::new(-slope.x, 1.0, -slope.y).normalize(),
            rise: waves.rise(Vec2::ZERO),
        })
    }

    /// Meters of water over the lower end of an upright thing, zero if none of
    /// it is in the water.
    pub fn depth_over(&self, feet: Vec3, height: f32) -> f32 {
        // Most things are nowhere near: do not count the waves for them.
        let highest = self.origin.y + self.water.wave_height * 0.5;
        if feet.y >= highest || feet.y + height < self.bottom() {
            return 0.0;
        }
        self.sample(feet.x, feet.z).map_or(0.0, |surface| {
            (surface.height - feet.y.max(self.bottom())).max(0.0)
        })
    }
}

/// The time of the waves. It belongs to the running scene and is not in files.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct WaterTime {
    /// After the last fixed step.
    steps: f64,
    /// The moment that scripts, physics and the picture now deal with.
    now: f64,
    preview: bool,
}

impl Scene {
    pub fn set_water(&mut self, entity: Entity, water: Water) -> Result<(), SceneError> {
        self.check_entity(entity)?;
        water.validate()?;
        if !self.translation_only_chain(entity) {
            return Err(SceneError::WaterTransform(entity));
        }
        self.set_component(entity, water)
    }

    /// Seconds that the waves have moved for.
    pub fn water_time(&self) -> f64 {
        self.water.now
    }

    /// The time at the last fixed step, which a saved game keeps.
    pub fn water_steps(&self) -> f64 {
        self.water.steps
    }

    pub fn set_water_time(&mut self, seconds: f64) {
        self.water.steps = seconds;
        self.water.now = seconds;
    }

    /// One fixed step. Until the frame is shown, this is the current moment.
    pub fn step_water(&mut self, dt: f64) {
        self.water.steps += dt;
        self.water.now = self.water.steps;
    }

    /// Go to the moment that a frame shows: `behind` seconds before the last
    /// fixed step, like the poses of moving bodies.
    pub fn show_water(&mut self, behind: f64) {
        self.water.now = (self.water.steps - behind).max(0.0);
    }

    /// Let the waves run while the scene is only edited.
    pub fn set_water_preview(&mut self, on: bool) {
        self.water = WaterTime {
            preview: on,
            ..Default::default()
        };
    }

    pub fn water_preview(&self) -> bool {
        self.water.preview
    }

    /// One frame of the preview.
    pub fn update_water_preview(&mut self, dt: f64) {
        if self.water.preview {
            self.step_water(dt);
        }
    }

    /// All water that is only moved, in no particular order.
    pub fn visit_waters(&self, mut visit: impl FnMut(WaterBody)) {
        self.visit_water_components(|entity, water| {
            if let Some(origin) = self.terrain_translation(entity) {
                visit(WaterBody {
                    entity,
                    water: *water,
                    origin,
                    time: self.water.now,
                });
            }
        });
    }

    /// The highest surface at a place.
    pub fn water_at(&self, x: f32, z: f32) -> Option<WaterSample> {
        let mut highest: Option<WaterSample> = None;
        self.visit_waters(|body| {
            if let Some(sample) = body.sample(x, z)
                && highest.is_none_or(|other| sample.height > other.height)
            {
                highest = Some(sample);
            }
        });
        highest
    }

    /// Meters of water over the lower end of an upright thing.
    pub fn water_depth(&self, feet: Vec3, height: f32) -> f32 {
        let mut depth = 0.0_f32;
        self.visit_waters(|body| depth = depth.max(body.depth_over(feet, height)));
        depth
    }

    /// The nearest surface that a ray meets, with the distance to it.
    pub fn raycast_water(
        &self,
        origin: Vec3,
        direction: Vec3,
        max_distance: f32,
    ) -> Option<(Entity, f32)> {
        if !origin.is_finite() || !max_distance.is_finite() || max_distance < 0.0 {
            return None;
        }
        let direction = direction.try_normalize()?;
        let mut hit = None;
        let mut closest = max_distance;
        self.visit_waters(|body| {
            if let Some(distance) = ray_surface(&body, origin, direction, closest) {
                closest = distance;
                hit = Some((body.entity, distance));
            }
        });
        hit
    }
}

/// Walk along the ray through the layer of the waves and halve the step in
/// which it passes the surface.
fn ray_surface(body: &WaterBody, origin: Vec3, ray: Vec3, max: f32) -> Option<f32> {
    const STEPS: u32 = 256;
    let half = body.water.wave_height * 0.5;
    let waves = body.waves_at(origin.x, origin.z);
    let above = |distance: f32| {
        let at = origin + ray * distance;
        at.y - body.origin.y - waves.height(at.xz() - origin.xz())
    };
    let (mut from, mut to) = (0.0_f32, max);
    // The layer reaches a little farther, so that a flat one has a thickness.
    let layer = half + 1e-3;
    let size = body.water.size * 0.5;
    for (p, d, low, high) in [
        (origin.x - body.origin.x, ray.x, -size.x, size.x),
        (origin.y - body.origin.y, ray.y, -layer, layer),
        (origin.z - body.origin.z, ray.z, -size.y, size.y),
    ] {
        if d == 0.0 {
            if !(low..=high).contains(&p) {
                return None;
            }
        } else {
            let (a, b) = ((low - p) / d, (high - p) / d);
            from = from.max(a.min(b));
            to = to.min(a.max(b));
        }
    }
    if from > to {
        return None;
    }
    let step = (to - from) / STEPS as f32;
    let starts_above = above(from) > 0.0;
    let mut near = from;
    for index in 1..=STEPS {
        let far = from + step * index as f32;
        if (above(far) > 0.0) != starts_above {
            let mut span = (near, far);
            for _ in 0..16 {
                let middle = (span.0 + span.1) * 0.5;
                if (above(middle) > 0.0) == starts_above {
                    span.0 = middle;
                } else {
                    span.1 = middle;
                }
            }
            return Some(span.1);
        }
        near = far;
    }
    None
}

#[cfg(test)]
mod tests;
