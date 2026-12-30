//! The brook, the pond below the bridge and what the player does in them.
use std::sync::Arc;

use limb_navigation::{NavMap, Route, Search, Walker};
use limb_physics::StaticColliders;
use limb_scene::RenderGlobalTransform;

use super::*;

/// The middle of the pond.
const POND: Vec3 = Vec3::new(8.5, 0.6, 28.0);

impl Run {
    /// Meters of water over the player's feet, and whether the player swims.
    fn depth(&self) -> Result<(f32, bool)> {
        let player = self.entity("Player")?;
        let motion = self.sim.physics().character_motion(player);
        let feet = self.position("Player")? - Vec3::Y * 0.9;
        let swims = motion.context("the player's motion")?.swimming;
        Ok((self.scene().water_depth(feet, 1.8), swims))
    }

    /// Hold a key for so many seconds.
    fn hold(&mut self, key: Key, seconds: f32) -> Result<()> {
        self.input.press(key);
        for _ in 0..(seconds * 60.0) as usize {
            self.tick()?;
        }
        self.input.release(key);
        self.tick()
    }

    fn swims_and_has_free_hands(&mut self) -> Result<()> {
        for key in [Key::Q, Key::R] {
            self.tap(key)?;
            assert_eq!(self.overlay("Player")?, None, "{key:?}");
        }
        for button in [MouseButton::Left, MouseButton::Right] {
            self.click_mouse(button)?;
            assert_eq!(self.overlay("Player")?, None, "{button:?}");
        }
        assert_eq!(self.clip("Player")?.0, "swim");
        // The screen does not offer what a swimmer cannot do.
        assert_eq!(self.hints()?, (false, true));
        self.check_scripts()
    }

    /// Whether the screen names the keys of the spells, and those of a swimmer.
    fn hints(&self) -> Result<(bool, bool)> {
        let model = &self.sim.presentation().model;
        let mut panels = model.panels().iter();
        let counters = panels.find(|panel| panel.id == "counters");
        let counters = counters.context("the panel of the player")?;
        let has = |start: &str| {
            let mut widgets = counters.widgets().iter();
            widgets.any(|it| matches!(it, Widget::Text(text) if text.starts_with(start)))
        };
        Ok((has("[Q]"), has("[Space]")))
    }
}

#[test]
fn village_water_stays_in_its_bed_and_out_of_houses() -> Result<()> {
    let slots = tempfile::tempdir()?;
    let (run, _) = open(&slots)?;
    let terrain = run
        .assets
        .terrain(&"terrains/alderbrook.terrain.ron".parse()?);
    let terrain = terrain.context("the terrain")?;
    let side = 513;
    let point = |index: usize| {
        let (row, column) = (index / side, index % side);
        (column as f32 * 0.5 - 128.0, row as f32 * 0.5 - 128.0)
    };
    let wet: Vec<bool> = (0..side * side)
        .map(|index| {
            let (x, z) = point(index);
            let in_well = (x + 4.18).abs().max((z + 0.42).abs()) < 0.7;
            let ground = terrain.height_at(x, z).unwrap_or(f32::MAX);
            !in_well && run.scene().water_depth(Vec3::new(x, ground, z), 1.8) > 0.0
        })
        .collect();
    // All of it is one water with what flows under the bridge.
    let bridge = (256 + 3) * side + 256 + 15;
    let mut brook = vec![false; wet.len()];
    let mut next = vec![bridge];
    while let Some(index) = next.pop() {
        if wet[index] && !brook[index] {
            brook[index] = true;
            next.extend([index - 1, index + 1, index - side, index + side]);
        }
    }
    let area = brook.iter().filter(|wet| **wet).count();
    assert!(area > 1400, "{area} quarters of a square meter");
    for (index, wet) in wet.into_iter().enumerate() {
        assert_eq!(wet, brook[index], "water at {:?}", point(index));
    }
    // Nobody who stands somewhere in the village is in the water: neither the
    // residents, nor who is in the well, on the bridge or in a house.
    for name in ["Player", "Elin", "Rowan", "Meadow bandit", "Bandit archer"] {
        let feet = run.position(name)? - Vec3::Y * 0.9;
        assert_eq!(run.scene().water_depth(feet, 1.8), 0.0, "{name}");
    }
    for feet in [
        [-4.18, 0.6, -0.42],
        [7.5, 0.09, 1.55],
        [4.9, 0.0, -5.65],
        [0.0, 0.0, -4.8],
    ] {
        assert_eq!(run.scene().water_depth(feet.into(), 1.8), 0.0, "{feet:?}");
    }
    let well = run.scene().water_at(-4.18, -0.42).context("the well")?;
    assert!(well.height > 0.4 && well.height < 0.6);
    Ok(())
}

#[test]
fn village_player_swims_the_pond_dives_saves_under_water_and_climbs_out() -> Result<()> {
    let slots = tempfile::tempdir()?;
    let (mut run, _) = open(&slots)?;
    // From the western shore to the eastern one.
    run.place_player(Vec3::new(-0.5, 1.6, 28.0))?;
    run.look_along(Vec3::X)?;
    run.hold(Key::W, 0.5)?;
    assert_eq!(run.depth()?, (0.0, false));
    run.input.press(Key::W);
    assert_eq!(run.hints()?, (true, false));
    run.until(6.0, "swimming", |run| Ok(run.depth()?.1))?;
    // The head stays above the waves all the way.
    let mut deepest = 0.0_f32;
    let mut strokes = 0;
    run.until(20.0, "the other shore", |run| {
        let (depth, swims) = run.depth()?;
        deepest = deepest.max(depth);
        strokes += usize::from(swims && run.clip("Player")?.0 == "swim");
        Ok(run.position("Player")?.x > 15.0 && depth == 0.0)
    })?;
    run.input.release(Key::W);
    assert!(deepest < 1.75, "{deepest} m over the feet");
    assert!(strokes > 60, "{strokes}");
    for _ in 0..30 {
        run.tick()?;
    }
    run.click_mouse(MouseButton::Left)?;
    assert_eq!(run.overlay("Player")?.as_deref(), Some("attack"));

    // Down to the ground of the pond, and a slot is saved there.
    run.place_player(POND)?;
    run.until(2.0, "swimming", |run| Ok(run.depth()?.1))?;
    run.hold(Key::A, 0.4)?;
    run.swims_and_has_free_hands()?;
    run.hold(Key::C, 2.0)?;
    let (depth, swims) = run.depth()?;
    assert!(depth > 2.3 && swims, "{depth}");
    run.swims_and_has_free_hands()?;
    for _ in 0..60 {
        run.tick()?;
    }
    run.tap(Key::F5)?;
    let (at, time) = (run.position("Player")?, run.scene().water_time());
    assert!((run.depth()?.0 - depth).abs() < 0.1, "a diver stays below");
    run.place_player(Vec3::new(0.0, 0.92, 4.9))?;
    for _ in 0..30 {
        run.tick()?;
    }
    assert!(!run.depth()?.1);
    run.tap(Key::F9)?;
    assert!(run.position("Player")?.distance(at) < 0.1);
    assert!((run.scene().water_time() - time).abs() < 0.1);
    assert!(run.depth()?.1, "still in the water");
    run.swims_and_has_free_hands()?;

    // Up to the air, back to the western shore and out.
    run.hold(Key::Space, 2.5)?;
    let (depth, swims) = run.depth()?;
    assert!((depth - 1.53).abs() < 0.12 && swims, "{depth}");
    run.look_along(Vec3::NEG_X)?;
    run.input.press(Key::W);
    run.until(15.0, "the shore", |run| Ok(run.depth()? == (0.0, false)))?;
    run.input.release(Key::W);
    run.tap(Key::R)?;
    run.check_scripts()
}

/// Slots from before the pond keep their own scene, and that one has no water.
#[test]
fn village_pond_without_water_lets_the_player_out() -> Result<()> {
    let slots = tempfile::tempdir()?;
    let (mut run, _) = open(&slots)?;
    let pond = run.entity("Mill pond")?;
    run.sim.scene_mut().despawn_recursive(pond)?;
    for way in [Vec3::NEG_X, Vec3::X] {
        run.place_player(Vec3::new(8.69, 0.02, 28.4))?;
        run.look_along(way)?;
        for _ in 0..90 {
            run.tick()?;
        }
        let bottom = run.position("Player")?.y;
        assert!(bottom < -1.0, "{bottom}");
        run.input.press(Key::W);
        run.until(3.0, "the shore", |run| Ok(run.position("Player")?.y > 0.5))?;
        run.input.release(Key::W);
    }
    Ok(())
}

#[test]
fn village_water_slows_the_player_who_wades_through_the_brook() -> Result<()> {
    let slots = tempfile::tempdir()?;
    let (mut run, _) = open(&slots)?;
    let mut speed = |z: f32| -> Result<f32> {
        run.place_player(Vec3::new(7.6, 0.3, z))?;
        run.look_along(Vec3::Z)?;
        for _ in 0..40 {
            run.tick()?;
        }
        assert!(!run.depth()?.1, "it is a ford");
        run.hold(Key::W, 0.25)?;
        let from = run.position("Player")?;
        run.hold(Key::W, 0.25)?;
        Ok(run.position("Player")?.distance(from) / 0.25)
    };
    let brook = speed(5.0)?;
    assert!(brook > 2.0 && brook < 3.2, "{brook} m/s");
    Ok(())
}

#[test]
fn village_barrel_and_boat_ride_the_waves_and_let_the_player_go() -> Result<()> {
    let slots = tempfile::tempdir()?;
    let (mut run, _) = open(&slots)?;
    for _ in 0..240 {
        run.tick()?;
    }
    let (mut low, mut high) = (Vec3::MAX, Vec3::MIN);
    let start = run.position("Floating barrel")?;
    for _ in 0..900 {
        run.tick()?;
        let barrel = run.position("Floating barrel")?;
        (low, high) = (low.min(barrel), high.max(barrel));
        let boat = run
            .scene()
            .component::<RenderGlobalTransform>(run.entity("Moored boat")?);
        let boat = boat.context("the boat")?.0.w_axis;
        let surface = run.scene().water_at(boat.x, boat.z).context("the pond")?;
        assert!((boat.y - surface.height).abs() < 1e-4);
    }
    // A little more than half of it is above the water, and it does not drift
    // away.
    assert!(low.y > -0.35 && high.y < 0.0, "{low} to {high}");
    assert!(high.y - low.y > 0.02, "{low} to {high}");
    assert!(start.distance(run.position("Floating barrel")?) < 1.0);

    // A swimmer pushes the barrel, does not get through the boat, and comes
    // out from under it.
    run.place_player(Vec3::new(3.4, 0.6, start.z))?;
    run.look_along(Vec3::X)?;
    run.hold(Key::W, 3.0)?;
    let pushed = run.position("Floating barrel")?;
    assert!(pushed.x > start.x + 1.0, "{start} to {pushed}");
    let boat = run.position("Moored boat")?;
    run.place_player(boat + Vec3::new(-3.0, 0.8, 0.0))?;
    run.hold(Key::W, 2.0)?;
    assert!(run.position("Player")?.x < boat.x, "around the boat only");
    run.place_player(boat - Vec3::Y * 1.4)?;
    for _ in 0..240 {
        run.tick()?;
    }
    // Toward the shore a swimmer does not fit between the boat and the ground.
    run.look_along(Vec3::NEG_X)?;
    run.hold(Key::W, 2.0)?;
    let player = run.position("Player")?;
    assert!(player.x < boat.x - 2.0, "{player} stuck under {boat}");
    run.check_scripts()
}

#[test]
fn village_ways_lead_around_the_pond() -> Result<()> {
    let slots = tempfile::tempdir()?;
    let (run, _) = open(&slots)?;
    let colliders = StaticColliders::collect(run.scene(), &run.assets);
    let geometry = Arc::new(colliders.geometry(&run.assets));
    let map = NavMap::build(geometry, Walker::default())?;
    let place = |x: f32, z: f32| {
        map.place(Vec3::new(x, 0.3, z))
            .with_context(|| format!("a place at {x}, {z}"))
    };
    let (west, east) = (place(0.0, 28.0)?, place(16.5, 28.0)?);
    let (mut search, mut route) = (Search::default(), Route::default());
    assert!(search.find(&map, west, east, &mut route));
    for leg in route.corners().windows(2) {
        for step in 0..=40 {
            let at = leg[0].lerp(leg[1], step as f32 / 40.0);
            let from_middle = (at - Vec2::new(8.5, 28.0)) / Vec2::new(8.0, 10.5);
            assert!(from_middle.length() > 0.55, "through the pond at {at}");
        }
    }
    assert!(map.place(Vec3::new(8.5, -2.75, 28.0)).is_none());
    Ok(())
}
