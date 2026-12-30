//! What scripts learn about their requests to save and load.

use limb_gameplay::slots_decoded_on_this_thread;
use limb_scene::ScriptComponent;

use super::*;

/// Writes every result down once, in the order of delivery. Facts belong to
/// the running world, so the notes also show which world has got a result.
const NOTES: &str = r#"
local function note(text)
    State.set("notes", (State.get("notes") or "") .. text .. ";")
end
local function take()
    for _, result in ipairs(Game.take_save_results()) do
        note(string.format("%d %s %s %s", result.request_id, result.operation, result.slot,
            if result.status == "ok" then "ok" else result.reason)
            .. (if result.backup_created then " copy" else ""))
    end
end
"#;

fn play(f: &Fixture, script: &str) -> Result<(Simulation, Uuid)> {
    let path = f.assets.root().join("scripts/saves.luau");
    fs::create_dir_all(path.parent().context("script fixture parent")?)?;
    fs::write(&path, format!("{NOTES}\n{script}"))?;
    let mut scene = Scene::new();
    let entity = tagged(&mut scene, "Arrival")?;
    scene.set_script(entity, ScriptComponent::new("scripts/saves.luau"))?;
    let uuid = scene.uuid(entity).context("script UUID")?;
    f.write_scene("scenes/main.ron", &scene)?;
    f.write_scene("scenes/house.ron", &scene)?;
    Ok((f.simulation(scene), uuid))
}

fn step(simulation: &mut Simulation, f: &mut Fixture, key: Option<Key>) -> Result<()> {
    let mut input = InputState::default();
    if let Some(key) = key {
        input.press(key);
    }
    simulation.tick_project_with_input(DT, &mut f.assets, &mut input)?;
    Ok(())
}

fn notes(simulation: &Simulation) -> Result<String> {
    Ok(match simulation.facts().get("notes")? {
        Some(Fact::String(notes)) => notes.clone(),
        _ => String::new(),
    })
}

#[test]
fn requests_from_a_paused_menu_are_answered_in_order_and_once() -> Result<()> {
    let mut f = Fixture::new()?;
    let (mut simulation, id) = play(
        &f,
        r#"return {
            on_start = function() Game.set_paused(true) end,
            on_ui = function()
                take()
                if Input.is_key_just_pressed("F5") then
                    assert(Game.save("quick", "first") == 1)
                    assert(Game.save("quick", "second") == 2)
                    assert(Game.save("other") == 3)
                    -- Being accepted is not a result yet.
                    assert(#Game.take_save_results() == 0)
                    assert(Game.save_status("quick") == "missing")
                elseif Input.is_key_just_pressed("F6") then
                    assert(Game.save_status("quick") == "ready")
                    local saves = Game.list_saves()
                    assert(#saves == 2)
                    for _, save in ipairs(saves) do
                        assert(save.label == (if save.slot == "quick" then "second" else nil))
                    end
                    note("listed")
                end
            end,
        }"#,
    )?;
    step(&mut simulation, &mut f, None)?;
    assert!(simulation.presentation().paused);
    step(&mut simulation, &mut f, Some(Key::F5))?;
    assert_eq!(notes(&simulation)?, "");
    step(&mut simulation, &mut f, None)?;
    let answered = "1 save quick ok;2 save quick ok;3 save other ok;";
    assert_eq!(notes(&simulation)?, answered);
    step(&mut simulation, &mut f, Some(Key::F6))?;
    step(&mut simulation, &mut f, None)?;
    assert_eq!(notes(&simulation)?, format!("{answered}listed;"));
    assert!(!simulation.is_script_faulted(id));
    assert_eq!(f.store.list()?.len(), 2);
    Ok(())
}

#[test]
fn a_failed_save_is_reported_and_leaves_the_earlier_one() -> Result<()> {
    let mut f = Fixture::new()?;
    let (mut simulation, id) = play(
        &f,
        r#"return {
            on_update = function()
                take()
                if Input.is_key_just_pressed("F5") then
                    Game.save("quick")
                elseif Input.is_key_just_pressed("F6") then
                    -- This value cannot be saved.
                    Game.state.broken = function() end
                    Game.save("quick")
                elseif Input.is_key_just_pressed("F7") then
                    Game.state.broken = nil
                    Game.save("folder")
                    Game.save("quick")
                end
            end,
        }"#,
    )?;
    let path = f.slots.join("slot-quick.ron");
    step(&mut simulation, &mut f, Some(Key::F5))?;
    let good = fs::read(&path)?;
    step(&mut simulation, &mut f, Some(Key::F6))?;
    assert_eq!(fs::read(&path)?, good, "the earlier save is still there");
    fs::create_dir(f.slots.join("slot-folder.ron"))?;
    step(&mut simulation, &mut f, Some(Key::F7))?;
    step(&mut simulation, &mut f, None)?;
    assert_eq!(
        notes(&simulation)?,
        "1 save quick ok;2 save quick snapshot_failed;3 save folder unreadable;4 save quick ok;"
    );
    assert!(!simulation.is_script_faulted(id));
    assert_ne!(fs::read(&path)?, good);
    Ok(())
}

#[test]
fn a_failed_load_keeps_the_world_and_a_successful_one_forgets_older_results() -> Result<()> {
    let mut f = Fixture::new()?;
    let (mut simulation, id) = play(
        &f,
        r#"return {
            on_update = function()
                take()
                State.add("frames", 1)
                if Input.is_key_just_pressed("F5") then
                    Game.save("quick")
                elseif Input.is_key_just_pressed("F6") then
                    note(Game.save_status("quick"))
                elseif Input.is_key_just_pressed("F9") then
                    Game.load("quick")
                elseif Input.is_key_just_pressed("F10") then
                    Game.save("other")
                    Game.load("quick")
                    Game.save("never")
                end
            end,
        }"#,
    )?;
    step(&mut simulation, &mut f, Some(Key::F9))?;
    step(&mut simulation, &mut f, Some(Key::F5))?;
    step(&mut simulation, &mut f, None)?;
    let mut expected = "1 load quick missing;2 save quick ok;".to_owned();
    assert_eq!(notes(&simulation)?, expected);

    let path = f.slots.join("slot-quick.ron");
    let good = fs::read_to_string(&path)?;
    let half = good.as_bytes()[..good.len() * 3 / 5].to_vec();
    // This one can be read, but the game cannot go on from it.
    let mut unknown = f.store.load("quick")?;
    unknown.music = Some("scenes/main.ron".into());
    for (request, contents, reason) in [
        (3, Some(half.clone()), "damaged"),
        (
            4,
            Some(good.replacen("version: 5,", "version: 6,", 1).into()),
            "unsupported_version",
        ),
        (5, None, "incompatible"),
    ] {
        match contents {
            Some(contents) => fs::write(&path, contents)?,
            None => f.store.save("quick", None, &unknown)?,
        }
        let revision = simulation.scene_revision();
        step(&mut simulation, &mut f, Some(Key::F9))?;
        step(&mut simulation, &mut f, None)?;
        expected += &format!("{request} load quick {reason};");
        assert_eq!(notes(&simulation)?, expected);
        assert_eq!(simulation.scene_revision(), revision);
        assert!(!simulation.is_script_faulted(id));
    }

    // The game saves over a damaged file, and says that a copy exists.
    fs::write(&path, &half)?;
    step(&mut simulation, &mut f, Some(Key::F5))?;
    step(&mut simulation, &mut f, None)?;
    expected += "6 save quick ok copy;";
    assert_eq!(notes(&simulation)?, expected);
    let mut copies = Vec::new();
    for entry in fs::read_dir(&f.slots)? {
        let path = entry?.path();
        let name = path.file_name().and_then(|name| name.to_str());
        if name.is_some_and(|name| name.starts_with("backup-quick-")) {
            copies.push(fs::read(path)?);
        }
    }
    assert!(copies.contains(&half));

    // The save of the same tick has succeeded, but it was made in the world
    // that the loaded one replaces.
    let revision = simulation.scene_revision();
    step(&mut simulation, &mut f, Some(Key::F10))?;
    assert_ne!(simulation.scene_revision(), revision);
    step(&mut simulation, &mut f, None)?;
    step(&mut simulation, &mut f, None)?;
    let saved_before_its_own_result = expected.replace("6 save quick ok copy;", "");
    assert_eq!(
        notes(&simulation)?,
        format!("{saved_before_its_own_result}8 load quick ok;")
    );
    let slots: Vec<_> = f.store.list()?.into_iter().map(|save| save.slot).collect();
    assert!(slots.contains(&"other".to_owned()));
    assert!(!slots.contains(&"never".to_owned()));
    Ok(())
}

#[test]
fn the_next_scene_gets_the_results_and_a_new_game_does_not() -> Result<()> {
    let mut f = Fixture::new()?;
    let (mut simulation, id) = play(
        &f,
        r#"return {
            on_update = function()
                take()
                if Input.is_key_just_pressed("F5") then
                    Game.save("before")
                    Game.change_scene("scenes/house.ron", "Arrival")
                    Game.save("after")
                    Game.load("before")
                elseif Input.is_key_just_pressed("F6") then
                    Game.save("last")
                    Game.new_game()
                    Game.save("never")
                end
            end,
        }"#,
    )?;
    step(&mut simulation, &mut f, Some(Key::F5))?;
    assert_eq!(
        simulation.active_scene(),
        Some(&"scenes/house.ron".parse()?)
    );
    step(&mut simulation, &mut f, None)?;
    assert_eq!(
        notes(&simulation)?,
        "1 save before ok;3 load before cancelled;"
    );
    // The game is saved where the player has just come to.
    step(&mut simulation, &mut f, None)?;
    assert!(notes(&simulation)?.ends_with(";2 save after ok;"));
    assert_eq!(f.store.load("after")?.active_scene, "scenes/house.ron");

    step(&mut simulation, &mut f, Some(Key::F6))?;
    assert_eq!(simulation.active_scene(), Some(f.project.startup_scene()));
    step(&mut simulation, &mut f, None)?;
    step(&mut simulation, &mut f, None)?;
    assert_eq!(notes(&simulation)?, "");
    assert!(!simulation.is_script_faulted(id));
    let mut slots: Vec<_> = f.store.list()?.into_iter().map(|save| save.slot).collect();
    slots.sort();
    assert_eq!(slots, ["after", "before", "last"]);
    Ok(())
}

#[test]
fn a_menu_over_many_large_slots_never_reads_them_in_a_frame() -> Result<()> {
    let mut f = Fixture::new()?;
    // One large slot, copied like in the report about the disabled script.
    let mut scene = Scene::new();
    for number in 0..1500 {
        tagged(&mut scene, &format!("Crate {number}"))?;
    }
    let mut large = f.simulation(scene);
    large.apply_game_command(&save("a0"), &mut f.assets)?;
    let first = f.slots.join("slot-a0.ron");
    for number in 1..12 {
        fs::copy(&first, f.slots.join(format!("slot-a{number}.ron")))?;
    }
    let good = fs::read(&first)?;
    assert!(good.len() > 300_000, "{} bytes", good.len());
    fs::write(f.slots.join("slot-half.ron"), &good[..good.len() / 2])?;
    fs::write(f.slots.join("slot-text.ron"), [0xff; 1000])?;
    fs::create_dir(f.slots.join("slot-folder.ron"))?;

    let (mut simulation, id) = play(
        &f,
        r#"
        local open = false
        return {
            on_ui = function()
                take()
                if Input.is_key_just_pressed("Escape") then
                    open = not open
                    Game.set_paused(open)
                end
                if open then
                    assert(#Game.list_saves() >= 12)
                    for number = 0, 11 do
                        assert(Game.save_status("a" .. number) == "ready")
                    end
                    assert(Game.save_status("half") == "damaged")
                    assert(Game.save_status("text") == "damaged")
                    assert(Game.save_status("folder") == "unreadable")
                    assert(Game.save_status("nothing") == "missing")
                end
                if Input.is_key_just_pressed("F5") then
                    Game.save("a3")
                    Game.save("mine")
                elseif Input.is_key_just_pressed("F9") then
                    Game.load("mine")
                end
            end,
        }"#,
    )?;
    // The real limit of 100 ms applies here.
    simulation.use_fixture_clock = false;
    let decoded = slots_decoded_on_this_thread();
    for _ in 0..3 {
        step(&mut simulation, &mut f, Some(Key::Escape))?;
        for _ in 0..5 {
            step(&mut simulation, &mut f, None)?;
        }
        // Long enough for another look at the files while the menu is open.
        std::thread::sleep(Duration::from_millis(550));
        step(&mut simulation, &mut f, None)?;
        step(&mut simulation, &mut f, Some(Key::Escape))?;
        step(&mut simulation, &mut f, None)?;
    }
    step(&mut simulation, &mut f, Some(Key::F5))?;
    step(&mut simulation, &mut f, None)?;
    assert_eq!(notes(&simulation)?, "1 save a3 ok;2 save mine ok;");
    assert_eq!(slots_decoded_on_this_thread(), decoded);
    // Loading does read the one slot, after the hooks and not in them.
    step(&mut simulation, &mut f, Some(Key::F9))?;
    assert_eq!(slots_decoded_on_this_thread(), decoded + 1);
    step(&mut simulation, &mut f, None)?;
    assert_eq!(notes(&simulation)?, "3 load mine ok;");
    assert!(!simulation.is_script_faulted(id));
    Ok(())
}
