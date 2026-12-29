//! The whole editor window without a system window, for tests of dragging.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::{Context, Result};
use egui::{
    DroppedFile, Event, HoveredFile, Key, Modifiers, PointerButton, Pos2, RawInput, Rect, Shape,
    TextureId, vec2,
};

use crate::{asset_browser::AssetDrag, camera::EditorCamera, dock::EditorDock, state::EditorState};

const TEXTURE: TextureId = TextureId::User(91);

pub(crate) struct Window {
    pub(crate) ctx: egui::Context,
    pub(crate) dock: EditorDock,
    pub(crate) focused: bool,
    /// Files that another program holds over the window, or lets go there.
    pub(crate) held: Vec<PathBuf>,
    pub(crate) dropped: Vec<PathBuf>,
}

#[derive(Debug)]
struct File(PathBuf);

impl DroppedFile for File {
    fn path(&self) -> &Path {
        &self.0
    }

    fn bytes(&self) -> Result<Vec<u8>, String> {
        std::fs::read(&self.0).map_err(|error| error.to_string())
    }
}

pub(crate) struct Picture {
    shapes: Vec<Shape>,
    selection: egui::Color32,
}

impl Window {
    pub(crate) fn new() -> Self {
        Self {
            ctx: egui::Context::default(),
            dock: EditorDock::default(),
            focused: true,
            held: Vec::new(),
            dropped: Vec::new(),
        }
    }

    pub(crate) fn frame(&mut self, state: &mut EditorState, events: Vec<Event>) -> Picture {
        let output = self.ctx.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1080.0, 680.0))),
                focused: self.focused,
                events,
                hovered_files: self
                    .held
                    .iter()
                    .map(|path| HoveredFile {
                        path: Some(path.clone()),
                        ..HoveredFile::default()
                    })
                    .collect(),
                dropped_files: self
                    .dropped
                    .drain(..)
                    .map(|path| Arc::new(File(path)) as _)
                    .collect(),
                ..RawInput::default()
            },
            |ui| {
                let camera = EditorCamera::default();
                self.dock.show(ui, TEXTURE, state, false, camera, 8192);
            },
        );
        let shapes = output.shapes.iter().map(|clipped| clipped.shape.clone());
        let picture = Picture {
            shapes: shapes.collect(),
            selection: self.ctx.global_style().visuals.selection.stroke.color,
        };
        output.drop_without_applying_deltas();
        picture
    }

    /// Hold a file of Asset Browser at a place and let it go there. Returns
    /// the picture before that.
    pub(crate) fn drop_asset(
        &mut self,
        state: &mut EditorState,
        path: &str,
        pos: Pos2,
    ) -> Result<Picture> {
        let button = |pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        self.frame(state, vec![Event::PointerMoved(pos)]);
        self.frame(state, vec![button(true)]);
        egui::DragAndDrop::set_payload(&self.ctx, AssetDrag(path.parse()?));
        // A tooltip is laid out before it is shown.
        self.frame(state, vec![Event::PointerMoved(pos)]);
        let picture = self.frame(state, vec![Event::PointerMoved(pos)]);
        self.frame(state, vec![button(false)]);
        Ok(picture)
    }

    /// Drag files from another program to a place and let them go. Returns
    /// the picture before that and the one after it.
    pub(crate) fn drop_files(
        &mut self,
        state: &mut EditorState,
        files: &[PathBuf],
        pos: Pos2,
    ) -> (Picture, Picture) {
        self.held = files.to_vec();
        self.frame(state, vec![Event::PointerMoved(pos)]);
        // A tooltip is laid out before it is shown.
        self.frame(state, vec![Event::PointerMoved(pos)]);
        let picture = self.frame(state, vec![Event::PointerMoved(pos)]);
        self.held.clear();
        self.dropped = files.to_vec();
        self.frame(state, vec![Event::PointerMoved(pos)]);
        self.frame(state, vec![]);
        (picture, self.frame(state, vec![]))
    }

    pub(crate) fn key(&mut self, state: &mut EditorState, key: Key) -> Picture {
        let event = |pressed| Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        self.frame(state, vec![event(true), event(false)])
    }
}

impl Picture {
    fn any(&self, mut found: impl FnMut(&Shape) -> bool) -> bool {
        fn visit(shape: &Shape, found: &mut dyn FnMut(&Shape) -> bool) -> bool {
            match shape {
                Shape::Vec(shapes) => shapes.iter().any(|shape| visit(shape, found)),
                shape => found(shape),
            }
        }
        self.shapes.iter().any(|shape| visit(shape, &mut found))
    }

    /// Is this place framed as one that takes the file?
    pub(crate) fn framed_at(&self, pos: Pos2) -> bool {
        self.any(|shape| {
            matches!(shape, Shape::Rect(rect)
                if rect.stroke.color == self.selection
                    && rect.fill == egui::Color32::TRANSPARENT
                    && rect.rect.contains(pos))
        })
    }

    pub(crate) fn says(&self, wanted: &str) -> bool {
        self.any(|shape| matches!(shape, Shape::Text(text) if text.galley.text().contains(wanted)))
    }

    pub(crate) fn text(&self, wanted: &str) -> Result<Pos2> {
        let mut found = None;
        self.any(|shape| {
            if let Shape::Text(text) = shape
                && text.galley.text() == wanted
            {
                found = Some(text.visual_bounding_rect().center());
            }
            false
        });
        found.with_context(|| format!("{wanted:?} is on the screen"))
    }

    pub(crate) fn viewport(&self) -> Result<Pos2> {
        let mut found = None;
        self.any(|shape| {
            if let Shape::Mesh(mesh) = shape
                && mesh.texture_id == TEXTURE
            {
                found = Some(mesh.calc_bounds().lerp_inside(vec2(0.5, 0.6)));
            }
            false
        });
        found.context("Viewport is on the screen")
    }
}
