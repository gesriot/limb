//! Headless readbacks of water: what is seen through it, before it and from
//! below, and that a frame without it stays the same.

use anyhow::{Context, Result};
use glam::{Mat4, Vec2, Vec3, Vec4};
use image::RgbaImage;
use limb_assets::{AlphaMode, AssetServer, MaterialData};
use limb_scene::{
    DayCycle, Entity, LightComponent, MeshComponent, ParticleEmitter, Scene, Transform, Water,
};

use crate::{
    GpuContext, GpuTimestampProfiler, PbrFrame, PbrRenderer, ViewportCamera, ViewportSettings,
    ViewportTarget,
    render_tests::{read_rgba8, save_png, test_gpu},
};

const SIZE: [u32; 2] = [320, 240];
const NOON: f64 = 13.0;
const NIGHT: f64 = 1.0;

/// A white floor three meters down, with a step that is 0.2 m under zero for
/// X below zero, a sun with a day cycle, and optionally water at zero.
struct Pool {
    gpu: GpuContext,
    viewport: ViewportTarget,
    renderer: PbrRenderer,
    assets: AssetServer,
    scene: Scene,
    sun: Entity,
    materials: usize,
}

impl Pool {
    fn new(name: &str) -> Result<Self> {
        let gpu = test_gpu(name)?;
        let renderer = PbrRenderer::new(&gpu.adapter, &gpu.device);
        let mut viewport = ViewportTarget::new(&gpu.device);
        viewport.resize(&gpu.device, SIZE);
        let mut scene = Scene::new();
        let sun = scene.spawn()?;
        scene.set_light(sun, LightComponent::default())?;
        scene.set_day_cycle(sun, DayCycle::default())?;
        let mut pool = Self {
            gpu,
            viewport,
            renderer,
            assets: AssetServer::new()?,
            scene,
            sun,
            materials: 0,
        };
        let white = Vec4::new(0.8, 0.8, 0.8, 1.0);
        pool.cube(Vec3::NEG_Y * 4.0, Vec3::new(60.0, 2.0, 60.0), white)?;
        let step = Vec3::new(-15.0, -1.7, 0.0);
        pool.cube(step, Vec3::new(30.0, 3.0, 60.0), white)?;
        Ok(pool)
    }

    fn cube(&mut self, position: Vec3, scale: Vec3, color: Vec4) -> Result<Entity> {
        self.materials += 1;
        let material = self.assets.add_material(
            format!("materials/{}.ron", self.materials).parse()?,
            MaterialData {
                base_color: color,
                metallic: 0.0,
                roughness: 0.9,
                alpha_mode: if color.w < 1.0 {
                    AlphaMode::Blend
                } else {
                    AlphaMode::Opaque
                },
                ..Default::default()
            },
        )?;
        let mesh = self.assets.mesh_handle(&"builtin://cube".parse()?)?;
        let entity = self.scene.spawn()?;
        let transform = Transform {
            position,
            scale,
            ..Default::default()
        };
        self.scene.set_transform(entity, transform)?;
        self.scene
            .set_mesh(entity, MeshComponent::new(mesh, material))?;
        Ok(entity)
    }

    fn water(&mut self, water: Water) -> Result<Entity> {
        let entity = self.scene.spawn()?;
        self.scene.set_water(entity, water)?;
        Ok(entity)
    }

    fn draw(&mut self, eye: Vec3, look: Vec3, hour: f64, msaa: bool) -> Result<RgbaImage> {
        let settings = ViewportSettings {
            grid: false,
            msaa,
            shadow_distance: 0.0,
            ..Default::default()
        };
        self.draw_with(eye, look, hour, settings)
    }

    fn draw_with(
        &mut self,
        eye: Vec3,
        look: Vec3,
        hour: f64,
        settings: ViewportSettings,
    ) -> Result<RgbaImage> {
        self.scene.propagate_transforms();
        let up = if look.x == eye.x && look.z == eye.z {
            Vec3::NEG_Z
        } else {
            Vec3::Y
        };
        let aspect = SIZE[0] as f32 / SIZE[1] as f32;
        let camera = ViewportCamera {
            position: eye,
            view_projection: Mat4::perspective_rh(1.0, aspect, 0.05, 200.0)
                * Mat4::look_at_rh(eye, look, up),
        };
        let mut encoder = self.gpu.device.create_command_encoder(&Default::default());
        self.renderer.encode(
            &self.gpu.device,
            &self.gpu.queue,
            &mut encoder,
            PbrFrame {
                target: (&self.viewport).into(),
                post_process: None,
                day_cycle: self.scene.day_cycle_sample(self.sun, hour * 3600.0),
                scene: &self.scene,
                assets: &self.assets,
                camera,
                settings,
            },
        )?;
        read_rgba8(&self.gpu, encoder, self.viewport.color_texture())
    }
}

fn murky() -> Water {
    Water {
        size: Vec2::splat(40.0),
        depth: 10.0,
        color: Vec3::new(0.02, 0.1, 0.12),
        clarity: 0.1,
        wave_height: 0.0,
        foam: 0.0,
        ..Default::default()
    }
}

/// Mean color of a square of 9 pixels.
fn patch(image: &RgbaImage, x: u32, y: u32) -> Vec3 {
    let mut sum = Vec3::ZERO;
    for pixel in 0..9 {
        let [r, g, b, _] = image.get_pixel(x - 1 + pixel % 3, y - 1 + pixel / 3).0;
        sum += Vec3::new(r.into(), g.into(), b.into());
    }
    sum / 9.0
}

fn differ(a: Vec3, b: Vec3) -> f32 {
    (a - b).abs().max_element()
}

#[test]
#[ignore = "requires a native graphics adapter, not a display server"]
fn deep_water_is_darker_and_takes_its_own_color() -> Result<()> {
    let name = "deep_water_is_darker_and_takes_its_own_color";
    let mut pool = Pool::new(name)?;
    let (eye, look) = (Vec3::Y * 6.0, Vec3::ZERO);
    let dry = pool.draw(eye, look, NOON, true)?;
    pool.water(Water {
        clarity: 2.0,
        ..murky()
    })?;
    for msaa in [false, true] {
        let wet = pool.draw(eye, look, NOON, msaa)?;
        save_png(name, &wet)?;
        let [shallow, deep] = [60, 260].map(|x| patch(&wet, x, 120));
        let bare = patch(&dry, 60, 120);
        assert!(shallow.x < bare.x - 5.0, "{shallow} of {bare}");
        assert!(shallow.x > deep.x + 60.0, "{shallow}, {deep}");
        assert!(deep.z > deep.x + 40.0, "not its color: {deep}");
    }
    Ok(())
}

#[test]
#[ignore = "requires a native graphics adapter, not a display server"]
fn a_thing_before_the_water_has_no_halo() -> Result<()> {
    let name = "a_thing_before_the_water_has_no_halo";
    let mut pool = Pool::new(name)?;
    pool.water(Water {
        clarity: 5.0,
        wave_height: 0.4,
        wave_length: 2.0,
        ripples: 1.0,
        ..murky()
    })?;
    let (eye, look) = (Vec3::new(8.0, 3.0, 4.0), Vec3::new(8.0, 0.8, 0.0));
    let without = [false, true].map(|msaa| pool.draw(eye, look, NOON, msaa));
    let red = Vec4::new(1.0, 0.0, 0.0, 1.0);
    // Above the highest wave, so that all of the red is before the water.
    pool.cube(Vec3::new(8.0, 0.8, 0.0), Vec3::new(0.7, 0.9, 0.7), red)?;
    for (msaa, without) in [false, true].into_iter().zip(without) {
        let (with, without) = (pool.draw(eye, look, NOON, msaa)?, without?);
        save_png(name, &with)?;
        let own = |x: i64, y: i64| {
            x >= 0
                && y >= 0
                && with
                    .get_pixel_checked(x as u32, y as u32)
                    .is_some_and(|pixel| pixel[0] > 90 && pixel[1] < 110 && pixel[2] < 110)
        };
        let mut around = 0;
        for (x, y, pixel) in with.enumerate_pixels() {
            let (x, y) = (i64::from(x), i64::from(y));
            // The edge itself may be a mix of both.
            if (-1..=1).any(|dx| (-1..=1).any(|dy| own(x + dx, y + dy))) {
                continue;
            }
            around += u32::from((-9..=9).any(|dx| own(x + dx, y)));
            // Close to the cube the water may show another bit of the floor.
            let before = without.get_pixel(x as u32, y as u32);
            let trace = i32::from(pixel[0]) - i32::from(before[0]);
            let other = i32::from(pixel[1]).abs_diff(before[1].into());
            assert!(
                trace < 8 && other < 8,
                "{pixel:?} instead of {before:?} at {x}, {y}, msaa {msaa}"
            );
        }
        assert!(around > 500, "the red cube is not in the picture");
    }
    Ok(())
}

#[test]
#[ignore = "requires a native graphics adapter, not a display server"]
fn translucent_things_keep_their_side_of_the_water() -> Result<()> {
    let name = "translucent_things_keep_their_side_of_the_water";
    let mut pool = Pool::new(name)?;
    pool.water(Water {
        clarity: 0.3,
        ..murky()
    })?;
    let above = Vec3::Y * 5.0;
    let below = Vec3::new(0.0, -0.6, 4.0);
    // From below the look is flat: there the surface mirrors the water.
    let views = [(above, Vec3::ZERO), (below, Vec3::new(0.0, -0.45, 0.0))];
    let plain = views.map(|(eye, look)| pool.draw(eye, look, NOON, true));
    let glass = Vec4::new(1.0, 0.1, 0.1, 0.7);
    let small = Vec3::splat(0.6);
    pool.cube(Vec3::new(-1.0, 1.0, -0.5), small, glass)?;
    pool.cube(Vec3::new(1.0, -1.5, -0.5), small, glass)?;
    for (x, y) in [(-1.0, 1.0), (1.0, -1.5)] {
        let smoke = pool.scene.spawn()?;
        let transform = Transform {
            position: Vec3::new(x, y, 1.0),
            ..Default::default()
        };
        pool.scene.set_transform(smoke, transform)?;
        pool.scene.set_particle_emitter(
            smoke,
            ParticleEmitter {
                rate: 0.0,
                burst: 1,
                speed: 0.0,
                start_size: 0.8,
                end_size: 0.8,
                start_color: Vec4::new(1.0, 0.1, 0.1, 1.0),
                end_color: Vec4::new(1.0, 0.1, 0.1, 1.0),
                ..Default::default()
            },
        )?;
    }
    pool.scene.propagate_transforms();
    pool.scene.update_particles(0.0);
    let [plain_above, plain_below] = plain;
    let (plain_above, plain_below) = (plain_above?, plain_below?);
    for msaa in [true, false] {
        let from_above = pool.draw(above, Vec3::ZERO, NOON, msaa)?;
        save_png(name, &from_above)?;
        let near = |x: f32, y: f32, z: f32| {
            let scale = 120.0 / 0.5_f32.tan() / (above.y - y);
            [160.0 + x * scale, 120.0 + z * scale].map(|v| v as u32)
        };
        for z in [-0.5, 1.0] {
            let [x, y] = near(-1.0, 1.0, z);
            let (over, bare) = (patch(&from_above, x, y), patch(&plain_above, x, y));
            assert!(over.x > bare.x + 60.0, "smoke or glass over the water");
            let [x, y] = near(1.0, -1.5, z);
            let (under, bare) = (patch(&from_above, x, y), patch(&plain_above, x, y));
            assert!(differ(under, bare) < 6.0, "it shines through: {under}");
        }
    }
    // Under water one sees the glass that is there, not the one outside.
    pool.cube(Vec3::new(-0.05, -0.6, 3.8), Vec3::splat(0.05), glass)?;
    pool.cube(Vec3::new(0.25, 0.4, 2.0), small, glass)?;
    let from_below = pool.draw(below, views[1].1, NOON, true)?;
    let red = |image: &RgbaImage| {
        let more = image.pixels().zip(plain_below.pixels());
        more.filter(|(a, b)| a[0] > b[0].saturating_add(25)).count()
    };
    assert!(red(&from_below) > 500, "{}", red(&from_below));
    let right = patch(&from_below, 260, 60);
    assert!(differ(right, patch(&plain_below, 260, 60)) < 6.0, "{right}");
    Ok(())
}

#[test]
#[ignore = "requires a native graphics adapter, not a display server"]
fn an_eye_under_water_sees_only_as_far_as_it_is_clear() -> Result<()> {
    let name = "an_eye_under_water_sees_only_as_far_as_it_is_clear";
    let mut pool = Pool::new(name)?;
    pool.water(Water {
        clarity: 3.0,
        wave_height: 0.2,
        ..murky()
    })?;
    let white = Vec4::new(0.9, 0.9, 0.9, 1.0);
    pool.cube(Vec3::new(1.5, -1.5, 3.4), Vec3::splat(0.5), white)?;
    pool.cube(Vec3::new(4.0, -1.5, -14.0), Vec3::new(3.0, 3.0, 1.0), white)?;
    let (eye, look) = (Vec3::new(2.0, -1.5, 5.0), Vec3::new(2.0, -1.4, 0.0));
    for msaa in [true, false] {
        let day = pool.draw(eye, look, NOON, msaa)?;
        save_png(name, &day)?;
        // The cube next to the eye, and the one that is 19 m away.
        let (near, far) = (patch(&day, 90, 120), patch(&day, 185, 118));
        let [left, right] = [15, 290].map(|x| patch(&day, x, 118));
        assert!(near.x > far.x + 50.0, "{near}, {far}");
        assert!(
            differ(far, left) < 6.0 && differ(far, right) < 6.0,
            "{far}: {left}, {right}"
        );
        assert!(far.z > far.x + 40.0, "{far}");
        // At night it is darker in every direction, but it is not all black.
        let night = pool.draw(eye, look, NIGHT, msaa)?;
        for (day, night) in day.pixels().zip(night.pixels()) {
            let light = |pixel: &image::Rgba<u8>| pixel.0[..3].iter().max().copied();
            assert!(light(night) < light(day), "{night:?}, {day:?}");
            assert!(light(night) > Some(20), "{night:?}");
        }
        // What is near and the way up stand out in it.
        let water = patch(&night, 15, 118);
        let above = patch(&pool.draw(eye, eye + Vec3::Y, NIGHT, msaa)?, 60, 60);
        for seen in [patch(&night, 90, 120), above] {
            assert!(differ(seen, water) > 20.0, "{seen} in {water}");
        }
    }
    // Straight up the sky is there, but dimmer than from the air.
    let up = eye + Vec3::Y;
    let from_below = patch(&pool.draw(eye, up, NOON, true)?, 60, 60);
    let settings = ViewportSettings {
        grid: false,
        underwater: false,
        shadow_distance: 0.0,
        ..Default::default()
    };
    let clear = pool.draw_with(eye, look, NOON, settings)?;
    let far = patch(&clear, 185, 118);
    assert!(from_below.x < far.x);
    assert!(far.min_element() > 90.0, "no water with Post off: {far}");
    Ok(())
}

#[test]
#[ignore = "requires a native graphics adapter, not a display server"]
fn a_frame_without_water_in_sight_is_the_same() -> Result<()> {
    let name = "a_frame_without_water_in_sight_is_the_same";
    let mut pool = Pool::new(name)?;
    pool.cube(Vec3::Y, Vec3::ONE, Vec4::new(0.2, 0.5, 0.9, 0.5))?;
    pool.cube(Vec3::X, Vec3::ONE, Vec4::new(0.9, 0.5, 0.2, 1.0))?;
    let (eye, look) = (Vec3::new(1.0, 2.0, 5.0), Vec3::Y);
    let draw = |pool: &mut Pool| {
        [false, true].map(|msaa| {
            let settings = ViewportSettings {
                msaa,
                ..Default::default()
            };
            pool.draw_with(eye, look, NOON, settings)
        })
    };
    let before = draw(&mut pool);
    // Behind the camera.
    let water = pool.water(murky())?;
    let away = Transform {
        position: Vec3::Z * 60.0,
        ..Default::default()
    };
    pool.scene.set_transform(water, away)?;
    for (before, after) in before.into_iter().zip(draw(&mut pool)) {
        assert!(before?.as_raw() == after?.as_raw());
    }
    // The same water in sight does change it.
    pool.scene.set_transform(water, Transform::default())?;
    let [seen, _] = draw(&mut pool);
    pool.scene.despawn_recursive(water)?;
    for (index, dry) in draw(&mut pool).into_iter().enumerate() {
        let dry = dry?;
        save_png(name, &dry)?;
        if index == 0 {
            assert!(dry.as_raw() != seen.as_ref().unwrap().as_raw());
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires a native graphics adapter, not a display server"]
fn scripts_find_the_surface_where_the_picture_shows_it() -> Result<()> {
    let name = "scripts_find_the_surface_where_the_picture_shows_it";
    let mut pool = Pool::new(name)?;
    let water = pool.water(Water {
        wave_height: 1.0,
        wave_length: 7.0,
        wave_direction: 30.0,
        ripples: 0.0,
        clarity: 0.05,
        ..murky()
    })?;
    pool.scene.set_water_time(1234.5);
    let eye = Vec3::new(3.0, 2.5, 2.0);
    let look = eye - Vec3::Y;
    let mark = Vec4::new(1.0, 0.0, 0.0, 1.0);
    let mut marks = Vec::new();
    for index in 0..20 {
        let (x, z) = ((index % 5) as f32 - 2.0, (index / 5) as f32 - 1.5);
        let (x, z) = (eye.x + x * 0.4, eye.z + z * 0.4);
        let height = pool.scene.water_at(x, z).unwrap().height;
        // A centimeter over the surface or under it.
        let over = index % 2 == 0;
        let y = height + if over { 0.01 } else { -0.01 };
        let size = Vec3::new(0.016, 0.0002, 0.016);
        pool.cube(Vec3::new(x, y, z), size, mark)?;
        marks.push((Vec3::new(x, y, z), over));
    }
    // The sun is low, so that it is not mirrored into the picture.
    let wet = pool.draw(eye, look, 17.5, false)?;
    save_png(name, &wet)?;
    pool.scene.despawn_recursive(water)?;
    let dry = pool.draw(eye, look, 17.5, false)?;
    for (at, over) in marks {
        let scale = 120.0 / 0.5_f32.tan() / (eye.y - at.y);
        let x = (160.0 + (at.x - eye.x) * scale) as u32;
        let y = (120.0 + (at.z - eye.z) * scale) as u32;
        let [wet, dry] = [&wet, &dry].map(|picture| picture.get_pixel(x, y).0);
        assert!(dry[0] > 150 && dry[1] < 120, "no mark at {x}, {y}: {dry:?}");
        // A mark over the water stays as it is, one under it gets darker.
        assert_eq!(wet == dry, over, "{at}: {wet:?} instead of {dry:?}");
    }
    Ok(())
}

#[test]
#[ignore = "requires a graphics adapter with render-pass timestamp queries"]
fn both_passes_of_a_frame_with_water_are_measured() -> Result<()> {
    let name = "both_passes_of_a_frame_with_water_are_measured";
    let mut pool = Pool::new(name)?;
    let required_features = wgpu::Features::TIMESTAMP_QUERY;
    if !pool.gpu.adapter.features().contains(required_features) {
        eprintln!("{name}: timestamp queries unavailable on this adapter");
        return Ok(());
    }
    let gpu = &mut pool.gpu;
    gpu.adapter = pollster::block_on(gpu.instance.request_adapter(&Default::default()))?;
    (gpu.device, gpu.queue) =
        pollster::block_on(gpu.adapter.request_device(&wgpu::DeviceDescriptor {
            required_features,
            ..Default::default()
        }))?;
    pool.renderer = PbrRenderer::new(&pool.gpu.adapter, &pool.gpu.device);
    pool.viewport = ViewportTarget::new(&pool.gpu.device);
    pool.viewport.resize(&pool.gpu.device, [1280, 720]);
    pool.water(murky())?;
    pool.scene.propagate_transforms();
    let eye = Vec3::Y * 6.0;
    for msaa in [false, true] {
        let (device, queue) = (&pool.gpu.device, &pool.gpu.queue);
        let mut profiler =
            GpuTimestampProfiler::new(device, queue, 8)?.context("timestamps were requested")?;
        for _ in 0..8 {
            let mut encoder = device.create_command_encoder(&Default::default());
            let frame = PbrFrame {
                target: (&pool.viewport).into(),
                post_process: None,
                day_cycle: None,
                scene: &pool.scene,
                assets: &pool.assets,
                camera: ViewportCamera {
                    position: eye,
                    view_projection: Mat4::perspective_rh(1.0, 16.0 / 9.0, 0.05, 200.0)
                        * Mat4::look_at_rh(eye, Vec3::ZERO, Vec3::NEG_Z),
                },
                settings: ViewportSettings {
                    grid: false,
                    msaa,
                    shadow_distance: 0.0,
                    ..Default::default()
                },
            };
            let timestamps = profiler.begin_frame(device, queue);
            let renderer = &mut pool.renderer;
            renderer.encode_with_timestamps(device, queue, &mut encoder, frame, timestamps)?;
            queue.submit([encoder.finish()]);
            profiler.end_frame()?;
        }
        let report = profiler.finish(device, queue)?;
        // What is between the measured passes is the part that was missed.
        let (mut whole, mut measured) = (0.0, 0.0);
        for sample in &report.samples {
            whole += sample.frame.as_secs_f64();
            let shadow = sample.shadow.unwrap_or_default();
            measured += (shadow + sample.main + sample.tonemap).as_secs_f64();
        }
        assert!(
            whole > 0.0 && measured > whole * 0.95,
            "{measured} of {whole} s"
        );
    }
    Ok(())
}
