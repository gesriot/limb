use glam::{DVec2, Quat, Vec2, Vec3};
use limb_assets::AssetServer;

use super::*;
use crate::{ComponentRegistry, DeserializeContext, SceneFile, SerializeContext, Transform};

fn at(position: Vec3) -> Transform {
    Transform {
        position,
        ..Default::default()
    }
}

fn water(scene: &mut Scene, position: Vec3, water: Water) -> Entity {
    let entity = scene.spawn().unwrap();
    scene.set_transform(entity, at(position)).unwrap();
    scene.set_water(entity, water).unwrap();
    entity
}

#[test]
fn every_field_goes_through_a_scene_file_and_the_time_does_not() {
    let authored = Water {
        size: Vec2::new(30.0, 12.5),
        depth: 2.5,
        color: Vec3::new(0.1, 0.2, 0.3),
        clarity: 7.0,
        wave_height: 0.25,
        wave_length: 3.0,
        wave_direction: -120.0,
        ripples: 0.75,
        foam: 1.5,
        flow: Vec2::new(0.5, -1.0),
    };
    let mut scene = Scene::new();
    let entity = water(&mut scene, Vec3::new(1.0, 2.0, 3.0), authored);
    let uuid = scene.uuid(entity).unwrap();
    scene.set_water_time(12.5);

    let mut assets = AssetServer::new().unwrap();
    let registry = ComponentRegistry::new();
    let context = SerializeContext { assets: &assets };
    let file = SceneFile::from_scene(&scene, &context, &registry).unwrap();
    let text = ron::to_string(&file).unwrap();
    assert!(!text.contains("12.5,time") && !text.contains("time:"));
    let file: SceneFile = ron::from_str(&text).unwrap();
    let loaded = file
        .into_scene(&mut DeserializeContext::new(&mut assets), &registry)
        .unwrap();
    let entity = loaded.entity_by_uuid(uuid).unwrap();
    assert_eq!(*loaded.component::<Water>(entity).unwrap(), authored);
    assert_eq!(loaded.water_time(), 0.0);
}

#[test]
fn a_wrong_field_is_named_with_its_range() {
    let mut scene = Scene::new();
    let entity = scene.spawn().unwrap();
    let good = Water::default();
    for (field, bad) in [
        (
            "size.x",
            Water {
                size: Vec2::new(0.0, 1.0),
                ..good
            },
        ),
        (
            "size.z",
            Water {
                size: Vec2::new(1.0, 5000.0),
                ..good
            },
        ),
        ("depth", Water { depth: 0.0, ..good }),
        (
            "color.g",
            Water {
                color: Vec3::new(0.0, 1.5, 0.0),
                ..good
            },
        ),
        (
            "clarity",
            Water {
                clarity: f32::NAN,
                ..good
            },
        ),
        (
            "wave_height",
            Water {
                wave_height: -0.1,
                ..good
            },
        ),
        (
            "wave_length",
            Water {
                wave_length: 0.0,
                ..good
            },
        ),
        (
            "wave_direction",
            Water {
                wave_direction: 400.0,
                ..good
            },
        ),
        (
            "ripples",
            Water {
                ripples: 2.0,
                ..good
            },
        ),
        ("foam", Water { foam: -1.0, ..good }),
        (
            "flow.z",
            Water {
                flow: Vec2::new(0.0, f32::INFINITY),
                ..good
            },
        ),
    ] {
        let error = scene.set_water(entity, bad).unwrap_err().to_string();
        assert!(error.contains(&format!("Water.{field}")), "{error}");
        assert!(scene.component::<Water>(entity).is_none());
    }
}

#[test]
fn water_and_its_parents_can_only_be_moved() {
    let mut scene = Scene::new();
    let parent = scene.spawn().unwrap();
    let child = water(&mut scene, Vec3::X, Water::default());
    scene.set_parent(child, Some(parent)).unwrap();
    scene.set_transform(parent, at(Vec3::Y * 2.0)).unwrap();
    assert_eq!(
        scene.terrain_translation(child),
        Some(Vec3::new(1.0, 2.0, 0.0))
    );

    let turned = Transform {
        rotation: Quat::from_rotation_y(0.3),
        ..Default::default()
    };
    let scaled = Transform {
        scale: Vec3::splat(2.0),
        ..Default::default()
    };
    for wrong in [turned, scaled] {
        for entity in [parent, child] {
            let error = scene.set_transform(entity, wrong).unwrap_err();
            assert!(matches!(error, SceneError::WaterTransform(found) if found == child));
        }
    }
    let other = scene.spawn().unwrap();
    scene.set_transform(other, turned).unwrap();
    assert!(scene.set_water(other, Water::default()).is_err());
    let error = scene.set_parent(child, Some(other)).unwrap_err();
    assert!(matches!(error, SceneError::WaterTransform(_)));
}

#[test]
fn the_surface_stays_within_its_height_and_has_the_right_slope_and_rise() {
    let water = Water {
        wave_height: 1.0,
        wave_length: 8.0,
        wave_direction: 30.0,
        ..Default::default()
    };
    let (mut low, mut high) = (0.0_f32, 0.0_f32);
    for index in 0..40_000 {
        let place = DVec2::new(f64::from(index % 200) * 0.37, f64::from(index / 200) * 0.41);
        let height = water
            .waves_at(place, f64::from(index) * 0.013)
            .height(Vec2::ZERO);
        (low, high) = (low.min(height), high.max(height));
    }
    assert!(low >= -0.5 && high <= 0.5, "{low}..{high}");
    // The authored height is not only a limit: the sea comes near it.
    assert!(low < -0.4 && high > 0.4, "{low}..{high}");

    let (place, time, d) = (DVec2::new(3.0, -7.0), 20.0, 1e-3);
    let here = water.waves_at(place, time);
    let height = |x: f64, z: f64, t: f64| {
        water
            .waves_at(place + DVec2::new(x, z), time + t)
            .height(Vec2::ZERO)
    };
    let slope = here.slope(Vec2::ZERO);
    let half = 0.5 / d as f32;
    assert!((slope.x - (height(d, 0.0, 0.0) - height(-d, 0.0, 0.0)) * half).abs() < 2e-3);
    assert!((slope.y - (height(0.0, d, 0.0) - height(0.0, -d, 0.0)) * half).abs() < 2e-3);
    let rise = (height(0.0, 0.0, d) - height(0.0, 0.0, -d)) * half;
    assert!((here.rise(Vec2::ZERO) - rise).abs() < 2e-3);
    // An offset is the same as asking for another place.
    let offset = here.height(Vec2::new(2.0, 1.5));
    assert!((offset - height(2.0, 1.5, 0.0)).abs() < 1e-5);
}

#[test]
fn waves_go_where_the_field_says_at_the_speed_of_deep_water() {
    let water = Water {
        wave_height: 1.0,
        wave_length: 10.0,
        wave_direction: 90.0,
        ..Default::default()
    };
    let longest = water.waves_at(DVec2::ZERO, 0.0).0[0];
    assert!(longest.vector.x > 0.0 && longest.vector.y.abs() < 1e-6);
    // The crest runs along +X at sqrt(g L / 2 pi).
    let speed = longest.speed / longest.vector.x;
    assert!((speed - (9.81_f32 * 10.0 / std::f32::consts::TAU).sqrt()).abs() < 1e-3);
    let moved = water.waves_at(DVec2::new(f64::from(speed), 0.0), 1.0).0[0];
    let turn = (moved.phase - longest.phase).rem_euclid(std::f32::consts::TAU);
    assert!(
        !(1e-3..std::f32::consts::TAU - 1e-3).contains(&turn),
        "{turn}"
    );
    // North is -Z.
    let north = Water {
        wave_direction: 0.0,
        ..water
    };
    assert!(north.waves_at(DVec2::ZERO, 0.0).0[0].vector.y < 0.0);
}

#[test]
fn neighbors_meet_and_a_moved_water_keeps_its_waves() {
    let mut scene = Scene::new();
    let sea = Water {
        size: Vec2::splat(10.0),
        wave_height: 0.8,
        ..Default::default()
    };
    let left = water(&mut scene, Vec3::ZERO, sea);
    let right = water(&mut scene, Vec3::X * 10.0, sea);
    scene.set_water_time(33.3);
    let bodies = |scene: &Scene| {
        let mut found = [None; 2];
        scene.visit_waters(|body| found[usize::from(body.entity == right)] = Some(body));
        found.map(Option::unwrap)
    };
    let [a, b] = bodies(&scene);
    for z in [-4.0, 0.0, 3.3] {
        assert_eq!(a.sample(5.0, z), b.sample(5.0, z));
    }
    let before = a.sample(1.0, 2.0).unwrap().height;
    scene
        .set_transform(left, at(Vec3::new(0.7, 3.0, -0.4)))
        .unwrap();
    let after = bodies(&scene)[0].sample(1.0, 2.0).unwrap().height;
    assert!((after - before - 3.0).abs() < 1e-5);
}

#[test]
fn a_hundred_hours_later_the_waves_are_as_smooth() {
    let water = Water {
        wave_height: 1.0,
        wave_length: 2.0,
        ..Default::default()
    };
    let hundred_hours = 360_000.0;
    let place = DVec2::new(4000.0, -4000.0);
    let largest_error = |start: f64| {
        let step = 1.0 / 240.0;
        (0..2000)
            .map(|index| {
                let time = start + f64::from(index) * step;
                let now = water.waves_at(place, time);
                let next = water.waves_at(place, time + step).height(Vec2::ZERO);
                // The rise in the middle of the step says how far it goes.
                let middle = water.waves_at(place, time + step * 0.5);
                let expected = middle.rise(Vec2::ZERO) * step as f32;
                (next - now.height(Vec2::ZERO) - expected).abs()
            })
            .fold(0.0_f32, f32::max)
    };
    let (first, last) = (largest_error(0.0), largest_error(hundred_hours));
    assert!(first < 2e-5 && last < 2e-5, "{first} and {last}");
}

#[test]
fn the_highest_water_counts_and_what_is_under_it_stays_dry() {
    let mut scene = Scene::new();
    let calm = Water {
        size: Vec2::new(4.0, 8.0),
        depth: 2.0,
        wave_height: 0.0,
        ..Default::default()
    };
    water(&mut scene, Vec3::ZERO, calm);
    water(
        &mut scene,
        Vec3::Y * 10.0,
        Water {
            size: Vec2::splat(2.0),
            ..calm
        },
    );
    let height = |x, z| scene.water_at(x, z).map(|sample| sample.height);
    assert_eq!(height(0.0, 0.0), Some(10.0));
    assert_eq!(height(0.0, 3.9), Some(0.0));
    assert_eq!((height(2.1, 0.0), height(0.0, 4.1)), (None, None));
    assert_eq!(scene.water_at(1.5, 0.0).unwrap().normal, Vec3::Y);

    let depth = |x: f32, y: f32| scene.water_depth(Vec3::new(x, y, 0.0), 1.8);
    assert_eq!((depth(1.5, 0.1), depth(1.5, -1.5)), (0.0, 1.5));
    assert_eq!(depth(3.0, -1.5), 0.0);
    // The cellar under the pond, and between the two waters.
    assert_eq!((depth(1.5, -4.0), depth(0.0, 5.0)), (0.0, 0.0));
    // Someone who stands a little below the bottom is still in the water.
    assert_eq!(depth(1.5, -2.1), 2.0);
}

#[test]
fn a_ray_meets_the_surface_from_both_sides() {
    let mut scene = Scene::new();
    let sea = water(
        &mut scene,
        Vec3::Y,
        Water {
            size: Vec2::splat(100.0),
            wave_height: 1.0,
            wave_length: 12.0,
            ..Default::default()
        },
    );
    scene.set_water_time(5.0);
    for (origin, ray) in [
        (Vec3::new(3.0, 9.0, -4.0), Vec3::new(0.4, -1.0, 0.3)),
        (Vec3::new(3.0, -9.0, -4.0), Vec3::new(-0.2, 1.0, 0.1)),
        (Vec3::new(-49.0, 3.0, 0.0), Vec3::new(1.0, -0.06, 0.0)),
    ] {
        let (entity, distance) = scene.raycast_water(origin, ray, 1000.0).unwrap();
        assert_eq!(entity, sea);
        let point = origin + ray.normalize() * distance;
        let surface = scene.water_at(point.x, point.z).unwrap().height;
        assert!((point.y - surface).abs() < 1e-3, "{point} and {surface}");
        assert_eq!(scene.raycast_water(origin, ray, distance - 0.1), None);
    }
    let up = scene.raycast_water(Vec3::Y * 5.0, Vec3::Y, 1000.0);
    let beside = scene.raycast_water(Vec3::new(60.0, 5.0, 0.0), -Vec3::Y, 1000.0);
    assert_eq!((up, beside), (None, None));
    // Calm water is flat, but is hit all the same.
    let calm = Water {
        wave_height: 0.0,
        ..Default::default()
    };
    scene.set_water(sea, calm).unwrap();
    let hit = scene.raycast_water(Vec3::Y * 5.0, -Vec3::Y, 10.0).unwrap();
    assert!((hit.1 - 4.0).abs() < 2e-3, "{hit:?}");
}

#[test]
fn the_shown_moment_is_behind_the_last_step() {
    let mut scene = Scene::new();
    scene.set_water_time(10.0);
    scene.step_water(0.5);
    assert_eq!((scene.water_steps(), scene.water_time()), (10.5, 10.5));
    scene.show_water(0.2);
    assert_eq!((scene.water_steps(), scene.water_time()), (10.5, 10.3));
    // Showing another frame of the same step does not add up.
    scene.show_water(0.1);
    assert_eq!(scene.water_time(), 10.4);
    // A new game starts at zero, not before it.
    scene.set_water_time(0.0);
    scene.show_water(0.5);
    assert_eq!(scene.water_time(), 0.0);
}
