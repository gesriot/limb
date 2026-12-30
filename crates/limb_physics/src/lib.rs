//! Scene-to-Rapier synchronization. No renderer or editor is needed.

mod conversion;
mod statics;

pub use statics::{HeightGrid, StaticColliders, StaticGeometry, StillWater};
pub use world::{CollisionEvent, FIXED_DT, Overlap, PhysicsError, PhysicsWorld, RayHit};

mod world;

#[cfg(test)]
mod tests;
