//! Water as scripts see it: what they place on it, and who swims in it.

use super::*;
use limb_scene::{CharacterController, RenderGlobalTransform, Water};

fn water(scene: &mut Scene, level: f32, water: Water) -> Result<Entity> {
    let entity = tagged(scene, "Water")?;
    scene.set_transform(
        entity,
        Transform {
            position: Vec3::Y * level,
            ..Default::default()
        },
    )?;
    scene.set_water(entity, water)?;
    Ok(entity)
}

fn run(f: &mut Fixture, sim: &mut Simulation, frames: usize, fps: f64) -> Result<()> {
    let mut input = InputState::default();
    for _ in 0..frames {
        let dt = Duration::from_secs_f64(1.0 / fps);
        sim.tick_project_with_input(dt, &mut f.assets, &mut input)?;
    }
    let scene = sim.scene();
    for &root in scene.roots() {
        let uuid = scene.uuid(root).context("a UUID")?;
        let name = scene.component::<Tag>(root);
        assert!(!sim.is_script_faulted(uuid), "{name:?}");
    }
    Ok(())
}

#[test]
fn a_boat_of_a_script_stays_on_the_water_that_is_shown() -> Result<()> {
    let mut f = Fixture::new()?;
    let mut scene = Scene::new();
    let waves = Water {
        size: glam::Vec2::splat(30.0),
        wave_height: 0.8,
        wave_length: 6.0,
        ..Default::default()
    };
    water(&mut scene, 1.0, waves)?;
    // The lower of two waters is not the surface.
    water(&mut scene, -1.0, waves)?;
    let boat = scripted(
        &f,
        &mut scene,
        "boat",
        r#"return {
            on_late_update = function(self)
                self.entity:set_position(3, Water.height_at(3, -2), -2)
                local x, y, z = Water.normal_at(3, -2)
                assert(y > 0.5 and math.abs(x * x + y * y + z * z - 1) < 0.00001)
                assert(Water.height_at(20, 0) == nil and Water.normal_at(20, 0) == nil)
            end,
        }"#,
    )?;
    let mut sim = f.simulation(scene);
    let (mut low, mut high) = (f32::INFINITY, f32::NEG_INFINITY);
    for _ in 0..600 {
        run(&mut f, &mut sim, 1, 144.0)?;
        let scene = sim.scene();
        let boat = scene.entity_by_uuid(boat).context("the boat")?;
        let shown = scene.component::<RenderGlobalTransform>(boat);
        let shown = shown.context("the boat")?.0.w_axis.y;
        let surface = scene.water_at(3.0, -2.0).context("the lake")?.height;
        assert!((shown - surface).abs() < 1e-5, "{shown} on {surface}");
        (low, high) = (low.min(shown), high.max(shown));
    }
    assert!(
        low > 0.6 && high < 1.4 && high - low > 0.3,
        "{low} to {high}"
    );
    Ok(())
}

#[test]
fn a_swim_is_the_same_at_any_frame_rate() -> Result<()> {
    let swim = |fps: f64| -> Result<(String, Vec3)> {
        let mut f = Fixture::new()?;
        let mut scene = Scene::new();
        for (x, top) in [(-10.0, 0.0), (10.0, -4.0), (17.0, 0.7)] {
            let ground = scene.spawn()?;
            scene.set_transform(
                ground,
                Transform {
                    position: Vec3::new(x, top - 5.0, 0.0),
                    ..Default::default()
                },
            )?;
            scene.set_collider(
                ground,
                ColliderComponent {
                    shape: ColliderShape::Cuboid {
                        half_extents: Vec3::new(if top > 0.0 { 5.0 } else { 10.0 }, 5.0, 10.0),
                    },
                    ..Default::default()
                },
            )?;
        }
        let lake = Water {
            size: glam::Vec2::splat(80.0),
            depth: 8.0,
            wave_height: 0.06,
            ..Default::default()
        };
        water(&mut scene, 0.2, lake)?;
        // Off the shore, down, up again, and out onto the other bank.
        let swimmer = scripted(
            &f,
            &mut scene,
            "swimmer",
            r#"
            local function say(self, what)
                local e, log = self.entity, Game.state.log or {}
                local depth = string.format("%.3f", e:water_depth())
                table.insert(log, self.step .. what .. depth .. tostring(e:is_swimming()))
                Game.state.log = log
            end
            return {
                on_start = function(self) self.step = 0 end,
                on_fixed_update = function(self)
                    local e = self.entity
                    self.step += 1
                    if self.step == 10 then e:set_move_velocity(2, 0) end
                    if self.step == 240 then e:set_swim_velocity(-1.5) end
                    if self.step == 330 then say(self, "deep") e:set_swim_velocity(1.5) end
                    if self.step == 480 then say(self, "up") end
                    if self.step == 500 then e:jump(3) end
                    if self.step == 600 then say(self, "out") e:set_move_velocity(0, 0) end
                    if e:is_swimming() ~= self.swam then
                        self.swam = e:is_swimming()
                        say(self, "turn")
                    end
                end,
            }"#,
        )?;
        let entity = scene.entity_by_uuid(swimmer).context("the swimmer")?;
        scene.set_transform(
            entity,
            Transform {
                position: Vec3::new(-3.0, 0.95, 0.0),
                ..Default::default()
            },
        )?;
        scene.set_character_controller(entity, CharacterController::default())?;
        let mut sim = f.simulation(scene);
        run(&mut f, &mut sim, (11.0 * fps) as usize, fps)?;
        let entity = sim.scene().entity_by_uuid(swimmer).context("the swimmer")?;
        let at = sim.scene().world_position_now(entity).context("a place")?;
        Ok((game_text(&sim)?, at))
    };
    let (log, at) = swim(60.0)?;
    for part in ["deep", "up", "out"] {
        assert!(log.contains(part), "{log}");
    }
    // On the other bank, 0.5 m over the water.
    assert!(at.x > 12.0 && (at.y - 1.61).abs() < 0.03, "{at}: {log}");
    for fps in [15.0, 240.0] {
        assert_eq!(swim(fps)?, (log.clone(), at), "{fps}");
    }
    Ok(())
}
