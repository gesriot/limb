use anyhow::{Context, Result};
use egui::{DragValue, Ui, vec2};
use limb_scene::{Uuid, Water};

use super::{
    Edit, Update,
    particles::{number, row},
};
use crate::state::{EditorMode, EditorState};

pub(super) fn draw(ui: &mut Ui, state: &mut EditorState, uuid: Uuid) -> Result<Edit> {
    let before = *state
        .scene()
        .component::<Water>(state.resolve(uuid)?)
        .context("registered Water is present")?;
    let mut water = before;
    let mut edit = Edit::default();
    ui.weak("The height of the object is the level of calm water.");
    for (label, value, range, speed) in [
        ("Size X (m)", &mut water.size.x, Water::SIZE_RANGE, 0.5),
        ("Size Z (m)", &mut water.size.y, Water::SIZE_RANGE, 0.5),
        ("Depth (m)", &mut water.depth, Water::DEPTH_RANGE, 0.05),
        (
            "Clarity (m)",
            &mut water.clarity,
            Water::CLARITY_RANGE,
            0.05,
        ),
        (
            "Wave height (m)",
            &mut water.wave_height,
            Water::WAVE_HEIGHT_RANGE,
            0.01,
        ),
        (
            "Wave length (m)",
            &mut water.wave_length,
            Water::WAVE_LENGTH_RANGE,
            0.05,
        ),
        (
            "Wave direction (°)",
            &mut water.wave_direction,
            Water::WAVE_DIRECTION_RANGE,
            1.0,
        ),
        ("Ripples", &mut water.ripples, Water::RIPPLES_RANGE, 0.01),
        ("Foam (m)", &mut water.foam, Water::FOAM_RANGE, 0.01),
        ("Flow X (m/s)", &mut water.flow.x, Water::FLOW_RANGE, 0.02),
        ("Flow Z (m/s)", &mut water.flow.y, Water::FLOW_RANGE, 0.02),
    ] {
        number(ui, label, value, (range, speed), &mut edit);
    }
    row(ui, "Color (RGB)", |ui, size| {
        ui.spacing_mut().item_spacing.x = 3.0;
        let size = vec2(((size.x - 6.0) / 3.0).max(32.0), size.y);
        for part in [&mut water.color.x, &mut water.color.y, &mut water.color.z] {
            let field = DragValue::new(part)
                .range(Water::COLOR_RANGE)
                .speed(0.002)
                .max_decimals(3);
            edit.drag(&ui.add_sized(size, field));
        }
    });
    if state.mode() == EditorMode::Edit {
        let on = state.scene().water_preview();
        let caption = if on { "Stop Preview" } else { "Preview Waves" };
        let button = ui
            .button(caption)
            .on_hover_text("All water of the scene. Waves stand still in Edit otherwise.");
        if button.clicked() {
            state.scene_mut().set_water_preview(!on);
        }
    }
    if water != before {
        edit.update = Some(Update::Water(water));
    }
    Ok(edit)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use limb_core::{InputState, logging::LogBuffer};

    use super::*;

    #[test]
    fn the_waves_run_only_in_a_preview_which_is_not_an_edit() -> Result<()> {
        let mut state = EditorState::new(LogBuffer::new(8))?;
        state.create_water(glam::Vec3::new(3.0, 1.0, -2.0))?;
        let uuid = state.selected.context("new water is selected")?;
        let entity = state.resolve(uuid)?;
        let water = |state: &EditorState| state.scene().component::<Water>(entity).map(|w| *w);
        assert_eq!(water(&state), Some(Water::default()));

        // One drag of a number is one step of Undo.
        state.begin_edit(uuid, "Water")?;
        for clarity in [5.0, 6.0, 7.0] {
            let next = Water {
                clarity,
                ..Water::default()
            };
            state.scene_mut().set_water(entity, next)?;
        }
        state.finish_edit()?;
        state.undo_or_redo(false)?;
        assert_eq!(water(&state), Some(Water::default()));
        state.undo_or_redo(true)?;
        assert_eq!(water(&state).map(|water| water.clarity), Some(7.0));

        let saved = (state.serialize(uuid, "Water")?, state.scene_state());
        let title = state.title();
        let mut input = InputState::default();
        let mut height = |state: &mut EditorState| -> Result<f32> {
            for _ in 0..30 {
                state.update_scene(Duration::from_millis(16), &mut input)?;
            }
            Ok(state.scene().water_at(3.0, -2.0).context("water")?.height)
        };
        let still = height(&mut state)?;
        assert_eq!(height(&mut state)?, still);
        state.scene_mut().set_water_preview(true);
        assert_ne!(height(&mut state)?, still);
        assert_ne!(state.scene().water_time(), 0.0);
        state.scene_mut().set_water_preview(false);
        assert_eq!(height(&mut state)?, still);
        assert_eq!(
            (state.serialize(uuid, "Water")?, state.scene_state()),
            saved
        );
        assert_eq!(state.title(), title);

        // Deleting the new water and bringing it back are Undo steps too.
        for _ in 0..2 {
            state.undo_or_redo(false)?;
        }
        assert!(state.resolve(uuid).is_err());
        state.undo_or_redo(true)?;
        assert!(state.resolve(uuid).is_ok());
        Ok(())
    }
}
