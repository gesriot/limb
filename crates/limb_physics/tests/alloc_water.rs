use std::{
    alloc::{GlobalAlloc, Layout, System},
    cell::Cell,
};

use anyhow::{Context, Result};
use glam::{Vec2, Vec3};
use limb_assets::AssetServer;
use limb_physics::PhysicsWorld;
use limb_scene::{
    CharacterController, ColliderComponent, RigidBodyComponent, Scene, Transform, Water,
};

thread_local! {
    static ALLOCATIONS: Cell<Option<usize>> = const { Cell::new(None) };
}

fn count() {
    let _ = ALLOCATIONS.try_with(|calls| {
        if let Some(value) = calls.get() {
            calls.set(Some(value + 1));
        }
    });
}

struct Counter;

// SAFETY: this wrapper forwards layouts and pointers intact to System.
unsafe impl GlobalAlloc for Counter {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count();
        // SAFETY: the allocator caller supplied a valid layout.
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        count();
        // SAFETY: the allocator caller supplied a valid layout.
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        count();
        // SAFETY: the allocator caller supplied the System pointer and layout.
        unsafe { System.realloc(ptr, layout, size) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: the allocator caller supplied the System pointer and layout.
        unsafe { System.dealloc(ptr, layout) };
    }
}

#[global_allocator]
static ALLOCATOR: Counter = Counter;

/// Allocations in 600 steps of a warm world.
fn allocations(masses: &[f32]) -> Result<Option<usize>> {
    let assets = AssetServer::new()?;
    let mut scene = Scene::new();
    // Two waters over each other.
    for depth in [3.0, 8.0] {
        let water = scene.spawn()?;
        scene.set_water(
            water,
            Water {
                size: Vec2::splat(80.0),
                depth,
                wave_height: 0.5,
                ..Default::default()
            },
        )?;
    }
    let swimmer = scene.spawn()?;
    scene.set_character_controller(swimmer, CharacterController::default())?;
    for (index, &mass) in (1..).zip(masses) {
        let entity = scene.spawn()?;
        let transform = Transform {
            position: Vec3::X * index as f32 * 3.0,
            ..Default::default()
        };
        scene.set_transform(entity, transform)?;
        let body = RigidBodyComponent {
            mass,
            ..Default::default()
        };
        scene.set_rigid_body(entity, body)?;
        scene.set_collider(entity, ColliderComponent::default())?;
    }
    let mut physics = PhysicsWorld::new();
    let mut run = || -> Result<()> {
        for _ in 0..600 {
            scene.snapshot_physics_transforms();
            scene.step_water(1.0 / 60.0);
            physics.sync_in(&mut scene, &assets)?;
            physics.step();
            physics.sync_out(&mut scene);
        }
        Ok(())
    };
    run()?;

    ALLOCATIONS.with(|calls| calls.set(Some(0)));
    let done = run();
    let allocations = ALLOCATIONS.with(|calls| calls.replace(None));
    done?;
    let motion = physics.character_motion(swimmer).context("the swimmer")?;
    assert!(motion.swimming);
    Ok(allocations)
}

#[test]
fn swimming_and_floating_do_not_allocate_after_the_first_steps() -> Result<()> {
    assert_eq!(allocations(&[])?, Some(0));
    // Rapier gives away its list of changed bodies in every step, whether a
    // body was moved by a script or by the water. There is nothing else.
    assert_eq!(allocations(&[1.0, 300.0, 700.0])?, Some(600));
    Ok(())
}
