use std::{collections::HashMap, mem::offset_of};

use glam::Mat4;
use limb_scene::{Transform, Water};

use super::*;
use crate::pbr::tests::verify_shader_layout;

fn sea(size: Vec2, wave_length: f32) -> Water {
    Water {
        size,
        wave_length,
        wave_height: 0.5,
        ..Default::default()
    }
}

fn scene(waters: &[(Vec3, Water)]) -> Scene {
    let mut scene = Scene::new();
    for &(position, water) in waters {
        let entity = scene.spawn().unwrap();
        let transform = Transform {
            position,
            ..Default::default()
        };
        scene.set_transform(entity, transform).unwrap();
        scene.set_water(entity, water).unwrap();
    }
    scene
}

fn camera(position: Vec3) -> ViewportCamera {
    let view = Mat4::look_to_rh(position, Vec3::new(0.3, -0.2, -1.0), Vec3::Y);
    ViewportCamera {
        view_projection: Mat4::perspective_rh(1.0, 1.6, 0.1, 5000.0) * view,
        position,
    }
}

/// The places of all vertices of a patch in smallest cells from the eye's one,
/// moved like in the shader, and its triangles over them.
fn vertices(patch: &Patch, level: f32, cell: f64, within: DVec2) -> Vec<[f64; 2]> {
    let scale = 1_i32 << (patch.level_order & 31);
    let mut places = Vec::new();
    for z in 0..=CELLS as i32 {
        for x in 0..=CELLS as i32 {
            let place = [patch.corner[0] + x * scale, patch.corner[1] + z * scale];
            let flat = DVec2::new(place[0].into(), place[1].into()) * cell - within;
            let away = flat.extend(level.into()).length();
            let reach = REACH * CELLS as f64 * cell * f64::from(scale);
            let turn = ((away / reach - 0.7) * 4.0).clamp(0.0, 1.0);
            let move_by =
                |place: i32, inner: i32| f64::from(place) - f64::from((inner & 1) * scale) * turn;
            places.push([move_by(place[0], x), move_by(place[1], z)]);
        }
    }
    places
}

#[test]
fn the_shader_reads_the_same_layout() -> anyhow::Result<()> {
    for source in [SHADER_1X, SHADER_4X] {
        verify_shader_layout(
            source,
            "WaterData",
            size_of::<WaterData>(),
            16,
            &[
                ("waves", offset_of!(WaterData, waves)),
                ("sky_light", offset_of!(WaterData, sky_light)),
                ("sun_light", offset_of!(WaterData, sun_light)),
                ("color", offset_of!(WaterData, color)),
                ("extinction", offset_of!(WaterData, extinction)),
                ("bounds", offset_of!(WaterData, bounds)),
                ("ripples", offset_of!(WaterData, ripples)),
                ("grid", offset_of!(WaterData, grid)),
                ("depth", offset_of!(WaterData, depth)),
                ("spare", offset_of!(WaterData, spare)),
            ],
        )?;
        assert!(source.contains(&format!("PATCH_REACH: f32 = {:.1};", REACH * CELLS as f64)));
        let sizes = RIPPLES.map(|[size, _]| size.to_string()).join(", ");
        assert!(source.contains(&format!("vec4<f32>({sizes})")), "{sizes}");
        assert!(source.contains(&format!("RIPPLE_TILE: f32 = {NOISE_CELLS}.0;")));
    }
    Ok(())
}

#[test]
fn the_grid_has_no_holes_between_its_levels() {
    let water = sea(Vec2::new(900.0, 700.0), 6.0);
    let scene = scene(&[(Vec3::new(3.3, 1.0, -7.7), water)]);
    let cell = smallest_cell(&water.waves_at(DVec2::ZERO, 0.0));
    for eye in [
        Vec3::new(10.03, 3.0, 4.71),
        Vec3::new(-200.4, 40.0, 90.2),
        Vec3::new(451.0, 1.5, -300.0),
    ] {
        let mut render = WaterRender::default();
        render.collect(&scene, camera(eye), None);
        let within = eye.xz().as_dvec2().rem_euclid(DVec2::splat(cell));
        let level = 1.0 - eye.y;
        // Each cell of the smallest size is counted once, and an edge that is
        // not on the outside belongs to two triangles.
        let mut area = 0.0;
        let mut edges: HashMap<[[u64; 2]; 2], i32> = HashMap::new();
        let mut levels = Vec::new();
        for patch in &render.patches {
            levels.push(patch.level_order & 31);
            let places = vertices(patch, level, cell, within);
            let side = CELLS as usize + 1;
            for z in 0..side - 1 {
                for x in 0..side - 1 {
                    let at = |dx: usize, dz: usize| places[(z + dz) * side + x + dx];
                    for [a, b, c] in [[(0, 0), (1, 1), (0, 1)], [(0, 0), (1, 0), (1, 1)]] {
                        let [a, b, c] = [at(a.0, a.1), at(b.0, b.1), at(c.0, c.1)];
                        if a == b || b == c || c == a {
                            continue;
                        }
                        // One of three places in a line still closes a gap: its
                        // height differs from the edge that it lies on.
                        let double = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
                        area += double.abs() * 0.5;
                        for (from, to) in [(a, b), (b, c), (c, a)] {
                            let bits = |place: [f64; 2]| place.map(|v| (v + 0.0).to_bits());
                            let mut edge = [bits(from), bits(to)];
                            edge.sort_unstable();
                            *edges.entry(edge).or_default() += 1;
                        }
                    }
                }
            }
        }
        levels.sort_unstable();
        levels.dedup();
        assert!(levels.len() > 5, "{levels:?}");
        assert!(render.patches.len() < 3000, "{}", render.patches.len());
        assert!(edges.values().all(|&count| count <= 2), "overlap at {eye}");
        // All edges with one triangle lie outside the water.
        let half = water.size.as_dvec2() * 0.5;
        let center = DVec2::new(3.3, -7.7);
        for (edge, _) in edges.iter().filter(|(_, count)| **count == 1) {
            let place = |end: [u64; 2]| {
                let cells = DVec2::from(end.map(f64::from_bits));
                (cells * cell - within + eye.xz().as_dvec2() - center).abs()
            };
            let middle = (place(edge[0]) + place(edge[1])) * 0.5;
            assert!(middle.cmpgt(half - 1e-3).any(), "a hole at {middle}");
        }
        assert!(area * cell * cell > (water.size.x * water.size.y).into());
    }
}

#[test]
fn the_grid_near_the_camera_follows_the_formula() {
    // The largest wave that the plan promises a centimeter for: one meter.
    for wave_length in [4.0, 7.9, 20.0, 60.0] {
        let water = Water {
            wave_height: 1.0,
            ..sea(Vec2::splat(400.0), wave_length)
        };
        let waves = water.waves_at(DVec2::ZERO, 12.3);
        let cell = smallest_cell(&waves) as f32;
        let mut worst = 0.0_f32;
        for index in 0..20_000 {
            let place = Vec2::new((index % 141) as f32, (index / 141) as f32) * 0.31;
            let corner = (place / cell).floor() * cell;
            let part = (place - corner) / cell;
            let at = |x: f32, z: f32| waves.height(corner + Vec2::new(x, z) * cell);
            let (low, high) = (at(0.0, 0.0), at(1.0, 1.0));
            let mesh = if part.x > part.y {
                let side = at(1.0, 0.0);
                low + part.x * (side - low) + part.y * (high - side)
            } else {
                let side = at(0.0, 1.0);
                low + part.y * (side - low) + part.x * (high - side)
            };
            worst = worst.max((mesh - waves.height(place)).abs());
        }
        assert!(worst < 0.01, "{worst} m with waves of {wave_length} m");
    }
}

#[test]
fn farther_patches_come_first_and_unseen_ones_are_left_out() {
    let scene = scene(&[
        (Vec3::new(0.0, 0.0, -100.0), sea(Vec2::splat(100.0), 8.0)),
        (Vec3::ZERO, sea(Vec2::splat(100.0), 8.0)),
    ]);
    let camera = camera(Vec3::new(5.0, 2.0, 30.0));
    let frustum = Frustum::from_view_projection(camera.view_projection);
    let mut render = WaterRender::default();
    render.collect(&scene, camera, None);
    let all = render.patches.len();
    // The water around the eye is the last one.
    assert_eq!(render.shown[1].body.origin, Vec3::ZERO);
    let runs = [0, 1].map(|index| render.shown[index].patches.clone());
    assert!(runs[0].start == 0 && !runs[0].is_empty() && !runs[1].is_empty());
    assert_eq!((runs[0].end, runs[1].end as usize), (runs[1].start, all));
    render.collect(&scene, camera, frustum.as_ref());
    assert!(render.visible() && render.patches.len() * 2 < all);

    // From behind nothing is seen, but the water is still there.
    let away = ViewportCamera {
        view_projection: Mat4::perspective_rh(1.0, 1.6, 0.1, 500.0)
            * Mat4::look_to_rh(Vec3::new(0.0, 5.0, 60.0), Vec3::Z, Vec3::Y),
        position: Vec3::new(0.0, 5.0, 60.0),
    };
    let frustum = Frustum::from_view_projection(away.view_projection);
    render.collect(&scene, away, frustum.as_ref());
    assert!(render.any() && !render.visible());
    assert!(!render.hides(Vec3::new(0.0, -1.0, 0.0)));
}

#[test]
fn a_point_is_behind_the_water_only_through_its_surface() {
    let water = Water {
        wave_height: 0.0,
        ..sea(Vec2::splat(20.0), 8.0)
    };
    let scene = scene(&[(Vec3::ZERO, water)]);
    let mut render = WaterRender::default();
    render.collect(&scene, camera(Vec3::new(0.0, 2.0, 5.0)), None);
    for (point, hidden) in [
        (Vec3::new(0.0, -1.0, 0.0), true),
        (Vec3::new(0.0, 1.0, 0.0), false),
        // Under the level, but the way to it passes beside the water.
        (Vec3::new(0.0, -1.0, 40.0), false),
        (Vec3::new(0.0, -0.1, -30.0), false),
    ] {
        assert_eq!(render.hides(point), hidden, "{point}");
    }
    render.collect(&scene, camera(Vec3::new(0.0, -2.0, 5.0)), None);
    assert!(render.hides(Vec3::Y) && !render.hides(-Vec3::Y));
    assert!(render.around_eye().is_some());
    render.collect(&scene, camera(Vec3::new(0.0, -6.0, 5.0)), None);
    assert!(render.around_eye().is_none(), "the cellar under the water");
}

#[test]
fn a_warm_frame_with_water_does_not_allocate() {
    let mut scene = scene(&[
        (Vec3::ZERO, sea(Vec2::splat(500.0), 8.0)),
        (Vec3::X * 500.0, sea(Vec2::splat(500.0), 8.0)),
    ]);
    let mut render = WaterRender::default();
    let place = |index: i32| Vec3::new(index as f32 * 0.7, 3.0, 0.0);
    // The whole way once: a place may need a few patches more than another.
    for index in 0..60 {
        render.collect(&scene, camera(place(index)), None);
    }
    for index in 0..60 {
        scene.step_water(1.0 / 60.0);
        let ((), counts) = crate::allocation_scope::measure(|| {
            render.collect(&scene, camera(place(index)), None);
        });
        assert_eq!(counts, (0, 0), "frame {index}");
    }
}

#[test]
fn the_light_from_above_is_that_of_the_upper_half() -> anyhow::Result<()> {
    let row = |light: f32| [[light, 2.0 * light, 0.0, 1.0]; 8];
    let pixels = [row(3.0), row(3.0), row(100.0), row(100.0)].concat();
    let light = light_from_above(&EnvironmentMapData::new(8, 4, pixels)?);
    assert!(light.abs_diff_eq(Vec3::new(3.0, 6.0, 0.0), 1e-4), "{light}");
    Ok(())
}
