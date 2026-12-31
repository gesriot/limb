//! The mouse wheel brings a graph nearer and takes it away.

use std::ops::RangeInclusive;

use egui::{Event, Id, Order, Pos2, Rect, TouchPhase, Ui, emath::TSTransform};

/// A turn of the wheel over a graph.
#[derive(Clone, Copy, Debug)]
pub struct Wheel {
    pointer: Pos2,
    factor: f32,
}

impl Wheel {
    /// Take the turn before the graph would scroll by it. Fingers on a
    /// trackpad begin and end, a wheel does not: they still move the graph.
    pub fn take(ui: &Ui, canvas: Rect) -> Option<Self> {
        let id = Id::new("graph-fingers");
        let mut fingers = ui.data(|data| data.get_temp(id)).unwrap_or(false);
        let speed = ui.ctx().options(|it| it.input_options.scroll_zoom_speed);
        let pointer = ui.input(|input| {
            for event in &input.events {
                if let Event::MouseWheel { phase, .. } = event {
                    match phase {
                        TouchPhase::Start => fingers = true,
                        TouchPhase::End | TouchPhase::Cancel => fingers = false,
                        TouchPhase::Move => {}
                    }
                }
            }
            input.pointer.latest_pos()
        });
        ui.data_mut(|data| data.insert_temp(id, fingers));
        let pointer = pointer.filter(|pos| !fingers && is_over(ui, canvas, *pos))?;
        let turn = ui.input_mut(|input| std::mem::take(&mut input.smooth_scroll_delta.y));
        (turn != 0.0).then(|| Self {
            pointer,
            factor: (turn * speed).exp(),
        })
    }

    /// What is under the pointer stays there.
    pub fn zoom(self, to_global: &mut TSTransform, scales: RangeInclusive<f32>) {
        let still = to_global.inverse() * self.pointer;
        let scale = to_global.scaling * self.factor;
        to_global.scaling = scale.clamp(*scales.start(), *scales.end());
        to_global.translation = self.pointer.to_vec2() - still.to_vec2() * to_global.scaling;
    }
}

/// Whether the pointer is over a graph, and not over a menu above it.
pub(crate) fn is_over(ui: &Ui, canvas: Rect, pos: Pos2) -> bool {
    let layer = ui.ctx().layer_id_at(pos);
    canvas.contains(pos) && layer.is_none_or(|layer| layer.order <= Order::Middle)
}
