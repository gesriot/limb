use anyhow::{Context, Result};
use limb_assets::MeshData;
use limb_scene::{
    ColliderComponent, ColliderShape, Entity, RigidBodyComponent, Scene, Transform, Water,
};

use super::*;

/// Water at zero over a floor at -6, with what is put into it.
struct Pool {
    scene: Scene,
    physics: PhysicsWorld,
    assets: AssetServer,
    water: Entity,
}

fn calm() -> Water {
    Water {
        size: Vec2::splat(200.0),
        depth: 10.0,
        wave_height: 0.0,
        ..Default::default()
    }
}

fn cube(size: f32) -> ColliderShape {
    ColliderShape::Cuboid {
        half_extents: Vec3::splat(size * 0.5),
    }
}

impl Pool {
    fn new(water: Water) -> Result<Self> {
        let mut scene = Scene::new();
        let entity = scene.spawn()?;
        scene.set_water(entity, water)?;
        let mut pool = Self {
            scene,
            physics: PhysicsWorld::new(),
            assets: AssetServer::new()?,
            water: entity,
        };
        let floor = pool.scene.spawn()?;
        pool.move_to(floor, Vec3::NEG_Y * 6.5)?;
        let shape = ColliderShape::Cuboid {
            half_extents: Vec3::new(100.0, 0.5, 100.0),
        };
        pool.scene.set_collider(
            floor,
            ColliderComponent {
                shape,
                ..Default::default()
            },
        )?;
        Ok(pool)
    }

    fn move_to(&mut self, entity: Entity, position: Vec3) -> Result<()> {
        let transform = Transform {
            position,
            ..Default::default()
        };
        Ok(self.scene.set_transform(entity, transform)?)
    }

    fn body(&mut self, position: Vec3, shape: ColliderShape, mass: f32) -> Result<Entity> {
        let entity = self.scene.spawn()?;
        self.move_to(entity, position)?;
        self.scene.set_rigid_body(
            entity,
            RigidBodyComponent {
                mass,
                ..Default::default()
            },
        )?;
        self.scene.set_collider(
            entity,
            ColliderComponent {
                shape,
                ..Default::default()
            },
        )?;
        Ok(entity)
    }

    fn step(&mut self) -> Result<()> {
        self.scene.snapshot_physics_transforms();
        self.scene.step_water(1.0 / 60.0);
        self.physics.sync_in(&mut self.scene, &self.assets)?;
        self.physics.step();
        self.physics.sync_out(&mut self.scene);
        Ok(())
    }

    fn run(&mut self, seconds: f32) -> Result<()> {
        for _ in 0..(seconds * 60.0) as usize {
            self.step()?;
        }
        Ok(())
    }

    fn position(&self, entity: Entity) -> Result<Vec3> {
        let pose = self.scene.component::<Transform>(entity);
        Ok(pose.context("a body in the pool")?.position)
    }

    fn sleeps(&self, entity: Entity) -> bool {
        self.physics.bodies[self.physics.body_states[&entity].handle].is_sleeping()
    }
}

#[test]
fn light_things_float_and_heavy_ones_sink() -> Result<()> {
    let mut pool = Pool::new(calm())?;
    let ball = ColliderShape::Ball { radius: 0.3 };
    let capsule = ColliderShape::Capsule {
        half_height: 0.3,
        radius: 0.2,
    };
    let half = pool.body(Vec3::new(0.0, 2.0, 0.0), cube(1.0), 500.0)?;
    let most = pool.body(Vec3::new(3.0, -3.0, 0.0), cube(1.0), 900.0)?;
    let ball = pool.body(Vec3::new(6.0, 1.0, 0.0), ball, 56.5)?;
    let capsule = pool.body(Vec3::new(9.0, 1.0, 0.0), capsule, 54.5)?;
    let stone = pool.body(Vec3::new(12.0, 1.0, 0.0), cube(1.0), 2500.0)?;
    pool.run(1.0)?;
    let from = pool.position(stone)?.y;
    pool.run(1.0)?;
    // In the air it would now fall at more than 15 m/s.
    let speed = from - pool.position(stone)?.y;
    assert!((0.5..3.0).contains(&speed), "{speed}");
    pool.run(15.0)?;
    for (entity, expected) in [
        (half, 0.0),
        (most, -0.4),
        (ball, 0.0),
        (capsule, 0.0),
        (stone, -5.5),
    ] {
        let height = pool.position(entity)?.y;
        assert!((height - expected).abs() < 0.03, "{height}, not {expected}");
        assert!(pool.sleeps(entity), "still moves at {expected}");
    }
    Ok(())
}

#[test]
fn a_mesh_floats_by_its_bounds_and_nothing_floats_below_the_bottom() -> Result<()> {
    let mut pool = Pool::new(calm())?;
    let builtin = pool.assets.mesh_handle(&"builtin://cube".parse()?)?;
    let size = pool.assets.mesh(builtin).map(MeshData::bounds);
    let size = size.context("the built-in cube")?;
    let volume = size.half_extents().element_product() * 8.0;
    let shape = ColliderShape::TriMesh {
        mesh: builtin,
        source_mesh_path: None,
    };
    let mesh = pool.body(Vec3::ZERO, shape, volume * 500.0)?;
    let dry = pool.body(Vec3::new(5.0, -12.0, 0.0), cube(1.0), 10.0)?;
    let outside = pool.body(Vec3::new(105.0, -1.0, 0.0), cube(1.0), 10.0)?;
    pool.run(1.0)?;
    for entity in [dry, outside] {
        let (velocity, _) = pool.physics.dynamic_velocity(entity).context("a body")?;
        assert!((velocity.y + 9.81).abs() < 0.2, "{velocity}");
    }
    pool.run(10.0)?;
    let height = pool.position(mesh)?.y;
    assert!(height.abs() < 0.03, "{height}");
    Ok(())
}

#[test]
fn a_large_crate_of_one_kilogram_neither_jumps_nor_shakes() -> Result<()> {
    let mut pool = Pool::new(calm())?;
    let crate_ = pool.body(Vec3::NEG_Y * 4.0, cube(1.0), 1.0)?;
    let (mut highest, mut fastest, mut speed) = (f32::NEG_INFINITY, 0.0_f32, 0.0);
    for _ in 0..600 {
        pool.step()?;
        let (velocity, _) = pool.physics.dynamic_velocity(crate_).context("the crate")?;
        fastest = fastest.max((velocity.y - speed).abs() * 60.0);
        speed = velocity.y;
        highest = highest.max(pool.position(crate_)?.y);
    }
    assert!(fastest <= GRAVITY * MAX_LIFT, "{fastest} m/s²");
    // It rests a quarter in the water, its center a quarter over it.
    assert!(highest < 0.5, "{highest}");
    let rest = pool.position(crate_)?;
    assert!((rest.y - 0.25).abs() < 0.02, "{rest}");
    for _ in 0..120 {
        pool.step()?;
        let moved = pool.position(crate_)?.distance(rest);
        assert!(moved < 1e-3, "{moved}");
    }
    Ok(())
}

#[test]
fn a_body_rides_the_waves_with_the_current() -> Result<()> {
    let mut pool = Pool::new(Water {
        wave_height: 0.6,
        wave_length: 8.0,
        flow: Vec2::new(0.3, -0.1),
        ..calm()
    })?;
    let heavy = pool.body(Vec3::ZERO, cube(0.6), 108.0)?;
    let light = pool.body(Vec3::new(4.0, 0.0, 0.0), cube(0.6), 1.0)?;
    pool.run(5.0)?;
    let start = [pool.position(heavy)?, pool.position(light)?];
    for _ in 0..20 * 60 {
        pool.step()?;
        // Half of the heavy one is under water, and a quarter of the light one.
        for (entity, over) in [(heavy, 0.0), (light, 0.15)] {
            let at = pool.position(entity)?;
            let surface = pool.scene.water_at(at.x, at.z).context("the lake")?;
            let off = at.y - surface.height - over;
            assert!(off.abs() < 0.12, "{off} m from its place on the wave");
            assert!(!pool.sleeps(entity));
        }
    }
    for (entity, start) in [heavy, light].into_iter().zip(start) {
        let moved = pool.position(entity)? - start;
        assert!((moved.x - 6.0).abs() < 0.6, "{moved}");
        assert!((moved.z + 2.0).abs() < 0.6, "{moved}");
    }
    Ok(())
}

#[test]
fn a_sleeping_body_wakes_when_the_level_changes() -> Result<()> {
    let mut pool = Pool::new(calm())?;
    let floats = pool.body(Vec3::ZERO, cube(1.0), 400.0)?;
    let lies = pool.body(Vec3::new(4.0, -5.4, 0.0), cube(1.0), 2000.0)?;
    pool.run(12.0)?;
    assert!(pool.sleeps(floats) && pool.sleeps(lies));
    let before = pool.position(floats)?.y;

    pool.move_to(pool.water, Vec3::Y * 0.5)?;
    pool.step()?;
    // The one on the floor is as deep in the water as before.
    assert!(!pool.sleeps(floats) && pool.sleeps(lies));
    pool.run(12.0)?;
    let risen = pool.position(floats)?.y - before;
    assert!((risen - 0.5).abs() < 0.02, "{risen}");
    assert!(pool.sleeps(floats));

    pool.scene.despawn_recursive(pool.water)?;
    pool.run(3.0)?;
    let height = pool.position(floats)?.y;
    assert!((height + 5.5).abs() < 0.02, "{height}");
    Ok(())
}

#[test]
fn a_body_in_slow_motion_does_not_stop_halfway() -> Result<()> {
    let mut pool = Pool::new(calm())?;
    // It sinks at about 0.1 m/s, much slower than what usually falls asleep.
    let entity = pool.body(Vec3::NEG_Y, cube(0.5), 130.0)?;
    pool.run(8.0)?;
    let first = pool.position(entity)?.y;
    pool.run(8.0)?;
    let second = pool.position(entity)?.y;
    assert!(second < first - 0.3, "{first}, then {second}");
    Ok(())
}

#[test]
fn rays_do_not_see_the_water() -> Result<()> {
    let mut pool = Pool::new(calm())?;
    pool.run(0.1)?;
    let from = Vec3::Y * 3.0;
    let ray = pool.physics.raycast(from, Vec3::NEG_Y, 20.0);
    assert!((ray.context("the floor")?.position.y + 6.0).abs() < 1e-3);
    let sphere = pool
        .physics
        .sphere_cast(from, Vec3::NEG_Y, 0.5, 20.0, |_| true);
    assert!((sphere.context("the floor")?.position.y + 5.5).abs() < 1e-3);
    Ok(())
}
