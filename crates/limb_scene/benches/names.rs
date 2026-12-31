//! The search for a name in scenes of objects with different components.
use std::hint::black_box;

use criterion::{BatchSize, BenchmarkId, Criterion, criterion_group, criterion_main};
use glam::Vec3;
use limb_scene::{Entity, LightComponent, Scene, SceneError, Tag, Transform};
use uuid::Uuid;

/// So many names are asked for in turn, as scripts do in a frame.
const ASKED: usize = 64;

fn uuid(index: usize) -> Uuid {
    // The order of the UUIDs is not that of the objects.
    Uuid::from_u128((index as u128 + 1).wrapping_mul(0x9e37_79b9_7f4a_7c15_f39c_c060_5ced_c835))
}

fn scene(tags: Vec<Tag>) -> Result<(Scene, Vec<Entity>), SceneError> {
    let mut scene = Scene::new();
    let mut entities = Vec::with_capacity(tags.len());
    for (index, tag) in tags.into_iter().enumerate() {
        let entity = scene.spawn_with_uuid(uuid(index))?;
        scene.set_tag(entity, tag)?;
        if index % 7 == 0 {
            scene.set_light(entity, LightComponent::default())?;
        }
        entities.push(entity);
    }
    Ok((scene, entities))
}

fn names(count: usize, prefix: &str) -> Vec<Tag> {
    (0..count)
        .map(|index| Tag(format!("{prefix} {index}")))
        .collect()
}

fn asked(count: usize, prefix: &str) -> Vec<String> {
    (0..ASKED)
        .map(|index| format!("{prefix} {}", index * count / ASKED))
        .collect()
}

fn bench_names(criterion: &mut Criterion) {
    const VALID: &str = "the scene of the benchmark is valid";
    let mut group = criterion.benchmark_group("names");
    for count in [1_000, 10_000] {
        let (mut own, entities) = scene(names(count, "Object")).expect(VALID);
        let shared = (0..count).map(|index| Tag(format!("Object {}", index / 10)));
        let (tens, _) = scene(shared.collect()).expect(VALID);
        let mut turn = 0;
        let mut next = move || {
            turn = (turn + 1) % ASKED;
            turn
        };
        let hits = asked(count, "Object");
        let misses = asked(count, "Nobody");
        let tenths = asked(count / 10, "Object");
        for (case, scene, names) in [
            ("hit", &own, &hits),
            ("miss", &own, &misses),
            ("ten_of_a_name", &tens, &tenths),
        ] {
            group.bench_function(BenchmarkId::new(case, count), |bench| {
                bench.iter(|| scene.find_by_name(black_box(&names[next()])));
            });
        }
        for (case, scene, names) in [
            ("unique_hit", &own, &hits),
            ("unique_of_ten", &tens, &tenths),
        ] {
            group.bench_function(BenchmarkId::new(case, count), |bench| {
                bench.iter(|| scene.find_unique_by_name(black_box(&names[next()])));
            });
        }
        let mut x = 0.0;
        group.bench_function(BenchmarkId::new("move_all_then_hit", count), |bench| {
            bench.iter(|| {
                x += 1.0;
                for &entity in &entities {
                    let pose = Transform {
                        position: Vec3::splat(x),
                        ..Default::default()
                    };
                    own.set_transform(entity, pose).expect(VALID);
                }
                own.find_by_name(black_box(&hits[next()]))
            });
        });
        let mut other = false;
        group.bench_function(BenchmarkId::new("rename_1_percent", count), |bench| {
            bench.iter_batched(
                || {
                    other = !other;
                    names(count / 100, if other { "Changed" } else { "Object" })
                },
                |tags| {
                    for (&entity, tag) in entities.iter().zip(tags) {
                        own.set_tag(entity, tag).expect(VALID);
                    }
                },
                BatchSize::PerIteration,
            );
        });
        for (case, tag) in [("load", None), ("load_one_name", Some("Object"))] {
            group.bench_function(BenchmarkId::new(case, count), |bench| {
                bench.iter_batched(
                    || match tag {
                        None => names(count, "Object"),
                        Some(name) => vec![Tag(name.into()); count],
                    },
                    |tags| scene(tags).expect(VALID),
                    BatchSize::PerIteration,
                );
            });
        }
    }
    group.finish();
}

criterion_group!(benches, bench_names);
criterion_main!(benches);
