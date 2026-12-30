use anyhow::{Context, Result};
use glam::{Quat, Vec2};
use limb_assets::AssetServer;
use limb_scene::{ColliderComponent, ColliderShape, RigidBodyComponent, Water};

use super::*;

struct Fixture {
    scene: Scene,
    physics: PhysicsWorld,
    assets: AssetServer,
    character: Entity,
}

impl Fixture {
    fn new(position: Vec3, config: CharacterController) -> Result<Self> {
        let assets = AssetServer::new()?;
        let mut scene = Scene::new();
        let physics = PhysicsWorld::new();
        let character = scene.spawn()?;
        scene.set_transform(
            character,
            Transform {
                position,
                ..Default::default()
            },
        )?;
        scene.set_character_controller(character, config)?;
        Ok(Self {
            scene,
            physics,
            assets,
            character,
        })
    }

    fn solid(&mut self, position: Vec3, rotation: Quat, half_extents: Vec3) -> Result<Entity> {
        let entity = self.scene.spawn()?;
        self.scene.set_transform(
            entity,
            Transform {
                position,
                rotation,
                ..Default::default()
            },
        )?;
        self.scene.set_collider(
            entity,
            ColliderComponent {
                shape: ColliderShape::Cuboid { half_extents },
                ..Default::default()
            },
        )?;
        Ok(entity)
    }

    fn ground(&mut self) -> Result<()> {
        self.solid(Vec3::Y * -0.2, Quat::IDENTITY, Vec3::new(20.0, 0.2, 20.0))?;
        Ok(())
    }

    fn tick(&mut self, n: usize) -> Result<()> {
        for _ in 0..n {
            self.scene.snapshot_physics_transforms();
            self.scene.step_water(1.0 / 60.0);
            self.physics.sync_in(&mut self.scene, &self.assets)?;
            self.physics.step();
            self.physics.sync_out(&mut self.scene);
        }
        Ok(())
    }

    fn position(&self, entity: Entity) -> Result<Vec3> {
        self.scene
            .component::<Transform>(entity)
            .map(|pose| pose.position)
            .context("fixture transform")
    }

    fn grounded(&self) -> bool {
        self.physics
            .character_motion(self.character)
            .is_some_and(|motion| motion.grounded)
    }

    fn walk_x(&mut self, speed: f32) {
        assert!(
            self.physics
                .set_character_move_velocity(self.character, Vec2::new(speed, 0.0))
        );
    }
}

#[test]
fn capsule_climbs_a_step_but_stops_at_a_wall() -> Result<()> {
    let mut f = Fixture::new(Vec3::new(-1.0, 0.94, 0.0), Default::default())?;
    f.ground()?;
    f.solid(
        Vec3::new(0.7, 0.12, 0.0),
        Quat::IDENTITY,
        Vec3::new(0.7, 0.12, 2.0),
    )?;
    f.solid(
        Vec3::new(1.4, 0.8, 0.0),
        Quat::IDENTITY,
        Vec3::new(0.1, 0.8, 2.0),
    )?;
    f.tick(20)?;
    assert!(f.grounded());
    f.walk_x(3.0);
    f.tick(80)?;
    let position = f.position(f.character)?;
    assert!(
        (0.97..=1.01).contains(&position.x),
        "capsule should stop before the wall: {position:?}"
    );
    assert!(
        (position.y - 1.15).abs() < 0.025,
        "capsule should stand on the step: {position:?}"
    );
    assert!(f.grounded());
    Ok(())
}

#[test]
fn capsule_climbs_a_walkable_slope_and_refuses_a_steeper_slope() -> Result<()> {
    let fixture = |degrees: f32| -> Result<_> {
        let mut f = Fixture::new(
            Vec3::new(-0.9, 0.94, 0.0),
            CharacterController {
                step_height: 0.0,
                ..Default::default()
            },
        )?;
        f.ground()?;
        let angle = degrees.to_radians();
        let rotation = Quat::from_rotation_z(angle);
        let center = rotation * Vec3::new(2.0, -0.1, 0.0);
        f.solid(center, rotation, Vec3::new(2.0, 0.1, 1.0))?;
        f.tick(20)?;
        f.walk_x(2.0);
        f.tick(85)?;
        f.position(f.character)
    };
    let allowed = fixture(40.0)?;
    let blocked = fixture(60.0)?;
    assert!(
        allowed.x > 0.7 && allowed.y > 1.6,
        "walkable slope: {allowed:?}"
    );
    assert!(
        blocked.x < 0.25 && blocked.y < 1.1,
        "steep slope: {blocked:?}"
    );
    Ok(())
}

#[test]
fn a_jump_lands_again_and_cannot_repeat_midair() -> Result<()> {
    let mut f = Fixture::new(Vec3::Y * 0.94, Default::default())?;
    f.ground()?;
    f.tick(20)?;
    let initial = f.position(f.character)?;
    assert!(f.grounded());
    assert!(f.physics.jump_character(f.character, 5.0));
    f.tick(12)?;
    assert!(!f.grounded());
    assert!(!f.physics.jump_character(f.character, 5.0));
    assert!(f.position(f.character)?.y > initial.y + 0.7);
    f.tick(70)?;
    assert!(f.grounded());
    assert!((f.position(f.character)?.y - initial.y).abs() < 0.005);
    Ok(())
}

#[test]
fn moving_a_capsule_pushes_a_dynamic_cube_with_configured_force() -> Result<()> {
    let displacement = |push_force| -> Result<f32> {
        let mut f = Fixture::new(
            Vec3::new(-1.2, 0.94, 0.0),
            CharacterController {
                push_force,
                ..Default::default()
            },
        )?;
        f.ground()?;
        let cube = f.solid(Vec3::Y * 0.4, Quat::IDENTITY, Vec3::splat(0.4))?;
        f.scene.set_rigid_body(
            cube,
            RigidBodyComponent {
                mass: 20.0,
                ..Default::default()
            },
        )?;
        f.tick(20)?;
        f.walk_x(2.0);
        f.tick(60)?;
        Ok(f.position(cube)?.x)
    };
    let pushed = displacement(CharacterController::default().push_force)?;
    let unchanged = displacement(0.0)?;
    assert!(pushed > 0.8, "push moved the cube only {pushed}m");
    assert!(
        unchanged.abs() < 0.01,
        "zero force moved the cube {unchanged}m"
    );
    Ok(())
}

#[test]
fn sphere_cast_detects_wall_radius_and_ignores_the_subject_and_sensors() -> Result<()> {
    let mut f = Fixture::new(Vec3::Y, Default::default())?;
    let wall = f.solid(
        Vec3::new(0.0, 1.0, 3.0),
        Quat::IDENTITY,
        Vec3::new(2.0, 2.0, 0.1),
    )?;
    let sensor = f.solid(Vec3::new(0.0, 1.0, 1.0), Quat::IDENTITY, Vec3::splat(0.2))?;
    f.scene.set_collider(
        sensor,
        ColliderComponent {
            shape: ColliderShape::Ball { radius: 0.2 },
            is_sensor: true,
            ..Default::default()
        },
    )?;
    // The query must work before Rapier's first step as well.
    f.physics.sync_in(&mut f.scene, &f.assets)?;
    let hit = f
        .physics
        .sphere_cast(Vec3::Y, Vec3::Z, 0.25, 4.0, |entity| entity != f.character)
        .context("camera sphere hits the wall")?;
    assert_eq!(hit.entity, wall);
    assert!(hit.normal.abs_diff_eq(Vec3::NEG_Z, 1e-5), "{hit:?}");
    assert!((hit.distance - 2.65).abs() < 0.001, "{hit:?}");
    assert!(hit.position.abs_diff_eq(Vec3::new(0.0, 1.0, 2.65), 0.001));
    let overlap = f
        .physics
        .sphere_cast(Vec3::Y, Vec3::Z, 0.25, 4.0, |_| true)
        .context("initial overlap")?;
    assert_eq!(overlap.entity, f.character);
    assert_eq!(overlap.distance, 0.0);
    Ok(())
}

#[test]
fn controller_does_not_use_visual_scale_and_cleans_up_its_collider() -> Result<()> {
    let mut f = Fixture::new(Vec3::Y * 0.94, Default::default())?;
    f.ground()?;
    f.scene.set_transform(
        f.character,
        Transform {
            position: Vec3::Y * 0.94,
            rotation: Quat::from_rotation_z(1.2),
            scale: Vec3::new(2.0, 4.0, 1.0),
        },
    )?;
    f.tick(20)?;
    assert!(f.grounded());
    assert!((f.position(f.character)?.y - 0.91).abs() < 0.002);
    assert_eq!(f.physics.collider_count(), 2);
    f.scene.despawn_recursive(f.character)?;
    f.tick(2)?;
    assert_eq!(f.physics.collider_count(), 1);
    assert!(f.physics.character_motion(f.character).is_none());
    Ok(())
}

#[test]
fn disabled_controller_has_no_capsule_and_stays_until_it_is_enabled() -> Result<()> {
    let mut f = Fixture::new(Vec3::Y * 0.94, Default::default())?;
    f.ground()?;
    // Neither of these may take over while the controller is off.
    f.scene
        .set_rigid_body(f.character, RigidBodyComponent::default())?;
    f.scene
        .set_collider(f.character, ColliderComponent::default())?;
    f.tick(20)?;
    assert_eq!(f.physics.collider_count(), 2);
    let (above, down) = (Vec3::Y * 5.0, Vec3::NEG_Y);
    let first = |f: &Fixture| f.physics.raycast(above, down, 9.0).map(|hit| hit.entity);
    assert_eq!(first(&f), Some(f.character));
    f.walk_x(3.0);
    f.tick(5)?;

    f.scene.set_character_enabled(f.character, false)?;
    f.scene.set_transform(
        f.character,
        Transform {
            position: Vec3::Y * 3.0,
            ..Default::default()
        },
    )?;
    f.tick(20)?;
    assert_eq!(f.position(f.character)?, Vec3::Y * 3.0);
    assert_eq!(f.physics.collider_count(), 1);
    assert_ne!(first(&f), Some(f.character));
    assert!(f.physics.character_motion(f.character).is_none());
    assert!(!f.physics.set_character_move_velocity(f.character, Vec2::X));

    f.scene.set_character_enabled(f.character, true)?;
    f.tick(80)?;
    assert!(f.grounded());
    let position = f.position(f.character)?;
    assert!(position.abs_diff_eq(Vec3::Y * 0.91, 0.002), "{position:?}");
    Ok(())
}

/// The feet of a character who swims at the surface are this far below it.
const FLOATS: f32 = 1.8 * FLOAT_DEPTH;

impl Fixture {
    fn water(&mut self, water: Water) -> Result<Entity> {
        let entity = self.scene.spawn()?;
        self.scene.set_water(
            entity,
            Water {
                size: Vec2::splat(200.0),
                depth: 20.0,
                ..water
            },
        )?;
        Ok(entity)
    }

    /// Calm water at zero over a floor.
    fn lake(depth: f32, feet: f32) -> Result<Self> {
        let at = Vec3::Y * (feet + 0.91);
        let mut f = Fixture::new(at, Default::default())?;
        f.solid(
            Vec3::NEG_Y * (depth + 0.5),
            Quat::IDENTITY,
            Vec3::new(50.0, 0.5, 50.0),
        )?;
        f.water(Water {
            wave_height: 0.0,
            ..Default::default()
        })?;
        Ok(f)
    }

    fn motion(&self) -> Result<CharacterMotion> {
        self.physics
            .character_motion(self.character)
            .context("the swimmer")
    }

    fn feet(&self) -> Result<f32> {
        Ok(self.position(self.character)?.y - 0.9)
    }

    fn swim(&mut self, speed: f32) {
        assert!(
            self.physics
                .set_character_swim_velocity(self.character, speed)
        );
    }
}

#[test]
fn a_character_walks_into_deep_water_swims_and_walks_out() -> Result<()> {
    // A beach that falls by one meter in four, from +2 to -4 m.
    let mut f = Fixture::new(Vec3::new(-4.0, 2.0, 0.0), Default::default())?;
    let slope = Quat::from_rotation_z(-0.25_f32.atan());
    let beach = slope * Vec3::NEG_Y * 0.5 + Vec3::new(4.0, -1.0, 0.0);
    f.solid(beach, slope, Vec3::new(16.0, 0.5, 5.0))?;
    f.water(Water::default())?;
    f.tick(30)?;
    assert!(f.grounded());

    let (mut changes, mut swimming) = (0, false);
    for speed in [2.0, -2.0] {
        f.walk_x(speed);
        for _ in 0..7 * 60 {
            f.tick(1)?;
            let motion = f.motion()?;
            changes += usize::from(motion.swimming != swimming);
            swimming = motion.swimming;
            assert!(!(motion.swimming && motion.grounded));
        }
        let feet = f.feet()?;
        if speed > 0.0 {
            assert!(swimming && (feet + FLOATS).abs() < 0.08, "{feet}");
        } else {
            assert!(f.grounded() && feet > 0.5, "{feet}");
        }
    }
    assert_eq!(changes, 2);
    Ok(())
}

#[test]
fn a_ford_is_waded_and_a_jump_works_there() -> Result<()> {
    let mut f = Fixture::lake(1.3, -1.3)?;
    f.tick(10)?;
    f.walk_x(2.0);
    for _ in 0..120 {
        f.tick(1)?;
        assert!(!f.motion()?.swimming && f.grounded());
    }
    assert!((f.position(f.character)?.x - 4.0).abs() < 0.05);
    assert!(f.physics.jump_character(f.character, 4.0));
    f.tick(10)?;
    assert!(f.feet()? > -1.0);
    f.tick(120)?;
    assert!(f.grounded());
    Ok(())
}

#[test]
fn a_fall_into_water_is_stopped_and_the_head_comes_up() -> Result<()> {
    let mut f = Fixture::lake(8.0, 5.0)?;
    let mut lowest = f32::INFINITY;
    for _ in 0..240 {
        f.tick(1)?;
        lowest = lowest.min(f.feet()?);
    }
    // At 10 m/s the character would be on the floor in less than a second.
    assert!((-3.0..-FLOATS).contains(&lowest), "{lowest}");
    let motion = f.motion()?;
    assert!(motion.swimming && motion.vertical_velocity.abs() < 0.01);
    let feet = f.feet()?;
    assert!((feet + FLOATS).abs() < 0.01, "{feet}");
    Ok(())
}

#[test]
fn a_swimmer_dives_holds_the_depth_and_comes_up() -> Result<()> {
    let mut f = Fixture::lake(8.0, -1.5)?;
    f.tick(60)?;
    f.swim(-1.5);
    f.tick(120)?;
    let deep = f.feet()?;
    assert!((deep + FLOATS + 3.0).abs() < 0.2, "{deep}");
    // There is nothing to jump from.
    f.swim(0.0);
    f.physics.jump_character(f.character, 6.0);
    f.tick(30)?;
    let held = f.feet()?;
    f.tick(60)?;
    assert!((f.feet()? - held).abs() < 1e-3 && held < deep + 0.05);
    f.swim(1.5);
    let mut highest = f32::NEG_INFINITY;
    for _ in 0..240 {
        f.tick(1)?;
        highest = highest.max(f.feet()?);
        assert!(f.motion()?.swimming);
    }
    assert!((highest + FLOATS).abs() < 0.02, "{highest}");
    // The bottom stops a dive like any floor.
    f.swim(-3.0);
    f.tick(300)?;
    let feet = f.feet()?;
    assert!((feet + 8.0 - CONTACT_GAP).abs() < 0.01, "{feet}");
    assert!(f.motion()?.swimming);
    Ok(())
}

#[test]
fn a_jump_at_the_surface_reaches_a_bank_of_half_a_meter() -> Result<()> {
    for speed in [1.0, 5.5] {
        let mut f = Fixture::lake(4.0, -1.5)?;
        f.solid(
            Vec3::new(4.0, -1.75, 0.0),
            Quat::IDENTITY,
            Vec3::new(2.0, 2.25, 5.0),
        )?;
        f.tick(10)?;
        f.walk_x(2.0);
        f.tick(120)?;
        assert!(f.motion()?.swimming, "without a jump the bank is too high");
        assert!(f.physics.jump_character(f.character, speed));
        f.tick(1)?;
        assert!(!f.motion()?.swimming);
        f.tick(60)?;
        let feet = f.feet()?;
        assert!(f.grounded() && (feet - 0.51).abs() < 0.02, "{feet}");
    }
    // Without a bank the character falls back and swims on.
    let mut f = Fixture::lake(4.0, -1.5)?;
    f.tick(60)?;
    assert!(f.physics.jump_character(f.character, 1.0));
    let mut highest = f32::NEG_INFINITY;
    for _ in 0..180 {
        f.tick(1)?;
        highest = highest.max(f.feet()?);
    }
    assert!((0.5..0.7).contains(&highest), "{highest}");
    assert!(f.motion()?.swimming);
    Ok(())
}

#[test]
fn a_swimmer_goes_up_and_down_with_the_waves() -> Result<()> {
    let mut f = Fixture::lake(8.0, -1.5)?;
    f.water(Water {
        wave_height: 0.8,
        wave_length: 9.0,
        ..Default::default()
    })?;
    f.tick(120)?;
    f.walk_x(1.0);
    let (mut low, mut high) = (f32::INFINITY, f32::NEG_INFINITY);
    for _ in 0..1200 {
        f.tick(1)?;
        let at = f.position(f.character)?;
        let surface = f.scene.water_at(at.x, at.z).context("the lake")?.height;
        let off = surface - f.feet()? - FLOATS;
        // The calm water at zero is over the troughs of the other one.
        assert!(f.motion()?.swimming && off.abs() < 0.1, "{off}");
        (low, high) = (low.min(at.y), high.max(at.y));
    }
    assert!(high - low > 0.25, "{low} to {high}");
    Ok(())
}

#[test]
fn small_waves_do_not_change_the_state_back_and_forth() -> Result<()> {
    for depth in [1.17, 1.25, 1.35, 1.4] {
        let mut f = Fixture::new(Vec3::Y * (0.91 - depth), Default::default())?;
        f.solid(
            Vec3::NEG_Y * (depth + 0.5),
            Quat::IDENTITY,
            Vec3::new(50.0, 0.5, 50.0),
        )?;
        f.water(Water {
            wave_height: 0.15,
            wave_length: 3.0,
            ..Default::default()
        })?;
        let (mut changes, mut swimming) = (0, false);
        for _ in 0..60 * 60 {
            f.tick(1)?;
            let now = f.motion()?.swimming;
            changes += usize::from(now != swimming);
            swimming = now;
        }
        assert!(changes < 2, "{changes} changes in {depth} m of water");
    }
    Ok(())
}

#[test]
fn the_motion_of_a_swimmer_is_restored() -> Result<()> {
    let run = |restore: bool| -> Result<_> {
        let mut f = Fixture::lake(8.0, -1.5)?;
        f.tick(60)?;
        f.swim(-1.0);
        f.walk_x(1.0);
        f.tick(50)?;
        if restore {
            let motion = f.motion()?;
            f.physics = PhysicsWorld::new();
            f.physics.sync_in(&mut f.scene, &f.assets)?;
            assert!(f.physics.restore_character_motion(f.character, motion));
        }
        f.tick(50)?;
        Ok((f.position(f.character)?, f.motion()?))
    };
    assert_eq!(run(false)?, run(true)?);
    Ok(())
}

#[test]
fn under_the_bottom_of_a_pond_it_is_dry() -> Result<()> {
    let mut f = Fixture::new(Vec3::new(0.0, -2.0, 0.0), Default::default())?;
    f.solid(
        Vec3::NEG_Y * 3.5,
        Quat::IDENTITY,
        Vec3::new(20.0, 0.5, 20.0),
    )?;
    let pond = f.water(Water::default())?;
    f.scene.set_water(
        pond,
        Water {
            depth: 1.0,
            ..Default::default()
        },
    )?;
    f.tick(60)?;
    assert!(f.grounded() && !f.motion()?.swimming);
    Ok(())
}
