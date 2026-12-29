//! The window of an import: where the files go, what to do about a taken
//! name, and what could not be imported.

use std::{collections::BTreeMap, path::PathBuf};

use anyhow::Result;
use egui::{Button, ComboBox, Id, Key, Modal, TextEdit, Ui};
use glam::Vec3;
use limb_assets::{AssetPath, GltfSource};
use limb_scene::{Tag, Uuid};

use super::{Answer, Batch, Clash, Opened, Placed, Settled, checked_folder, settle, split_path};
use crate::{
    asset_browser::{AssetKind, folder_address, to_asset_path},
    document_files::copy_set,
    scene_drop::{DropAnswer, DropPlace, ask_about_script},
    state::EditorState,
};

/// Where files from outside are put.
pub(crate) enum ImportPlace {
    /// Only into this folder of the project.
    Folder(PathBuf),
    /// Into the project and to this point of the world.
    Viewport(Vec3),
    /// Into the project and under this object, or beside the others.
    Hierarchy(Option<Uuid>),
}

/// Files that wait for an answer. Nothing of them is in the project yet.
struct Job {
    batch: Batch,
    place: ImportPlace,
    /// Put the models and the prefabs into the scene.
    add: bool,
    /// Give the script to the object under it.
    attach: bool,
    /// Where files go, by the usual folder of their kind.
    folders: BTreeMap<&'static str, String>,
    /// The kind whose folder the author types.
    typed: Option<&'static str>,
    answers: Vec<Answer>,
    for_all: Option<Answer>,
    error: Option<String>,
}

enum Step {
    Folders(Job),
    Taken {
        job: Job,
        clash: Clash,
        for_all: bool,
    },
    /// The object has another script.
    Script {
        job: Job,
        placed: Vec<Placed>,
        script: (Uuid, AssetPath),
    },
    Failed(String),
}

/// The files that an import has replaced.
pub(crate) struct ImportEvent {
    pub(crate) replaced: Vec<AssetPath>,
}

#[derive(Default)]
pub(crate) struct ImportDialog {
    step: Option<Step>,
    /// The folder that files of a kind went to last, by their usual one.
    last: BTreeMap<&'static str, String>,
}

impl Job {
    fn kinds(&self) -> impl Iterator<Item = AssetKind> {
        let sources = self.batch.sources.iter().map(|source| source.kind);
        sources.chain(self.batch.present.iter().map(|(kind, _)| *kind))
    }

    /// Does the scene take a file of this kind where it was dropped?
    fn answer(&self, kind: AssetKind, state: &EditorState) -> DropAnswer {
        let place = match self.place {
            ImportPlace::Folder(_) => return DropAnswer::Ignores,
            ImportPlace::Viewport(_) => DropPlace::Viewport,
            ImportPlace::Hierarchy(row) => DropPlace::Hierarchy(row),
        };
        match kind {
            AssetKind::Model | AssetKind::Prefab => state.drop_answer(kind, place),
            _ => DropAnswer::Ignores,
        }
    }

    /// The object that a script was dropped on. It has room for one.
    fn script_owner(&self) -> Option<Uuid> {
        let ImportPlace::Hierarchy(owner) = self.place else {
            return None;
        };
        let scripts = self.kinds().filter(|kind| *kind == AssetKind::Script);
        owner.filter(|_| scripts.count() == 1)
    }

    /// Every file with its address in the project, the new ones first.
    fn addresses<'a>(
        &'a self,
        placed: &'a [Placed],
    ) -> impl Iterator<Item = (AssetKind, &'a AssetPath)> {
        let present = self.batch.present.iter().map(|(_, address)| address);
        self.kinds()
            .zip(placed.iter().map(|placed| &placed.address).chain(present))
    }
}

impl ImportDialog {
    pub(crate) fn is_open(&self) -> bool {
        self.step.is_some()
    }

    /// Copy files into the project. The author is asked where they go when
    /// that was not a folder: the asset folder itself holds only folders.
    pub(crate) fn start(
        &mut self,
        paths: &[PathBuf],
        place: ImportPlace,
        state: &mut EditorState,
        unsaved: Vec<String>,
    ) -> Option<ImportEvent> {
        let batch = Batch::read(paths, state.assets.root());
        for (name, reason) in &batch.refused {
            tracing::warn!(file = %name, "Not imported: {reason}");
        }
        let folder = match &place {
            ImportPlace::Folder(folder) => folder_address(folder),
            ImportPlace::Viewport(_) | ImportPlace::Hierarchy(_) => String::new(),
        };
        let in_scene = !matches!(place, ImportPlace::Folder(_));
        let folders = batch
            .sources
            .iter()
            .map(|source| {
                let to = if !folder.is_empty() {
                    &folder
                } else if in_scene && let Some(last) = self.last.get(source.usual) {
                    last
                } else {
                    source.usual
                };
                (source.usual, to.to_owned())
            })
            .collect();
        let ask =
            in_scene || !batch.refused.is_empty() || folder.is_empty() && !batch.sources.is_empty();
        let job = Job {
            batch,
            place,
            add: true,
            attach: true,
            folders,
            typed: None,
            answers: Vec::new(),
            for_all: None,
            error: None,
        };
        if ask {
            self.step = Some(Step::Folders(job));
            return None;
        }
        self.go_on(job, state, unsaved)
    }

    /// Copy the files, or ask about the next taken name.
    fn go_on(
        &mut self,
        mut job: Job,
        state: &mut EditorState,
        unsaved: Vec<String>,
    ) -> Option<ImportEvent> {
        let settled = (|| {
            let opened = Opened::new(state, unsaved)?;
            settle(
                &job.batch.sources,
                |source| job.folders.get(source.usual).cloned().unwrap_or_default(),
                &job.answers,
                job.for_all,
                state.assets.root(),
                &opened,
            )
        })();
        match settled {
            Ok(Settled::Asks(clash)) => {
                self.step = Some(Step::Taken {
                    job,
                    clash,
                    for_all: false,
                });
                None
            }
            Ok(Settled::Placed(placed)) => {
                let script = job.script_owner().filter(|_| job.attach).and_then(|owner| {
                    let mut files = job.addresses(&placed);
                    let (_, path) = files.find(|(kind, _)| *kind == AssetKind::Script)?;
                    // The same script again would only lose its properties.
                    let has_it = state.script_of(owner).ok()? == path.to_string();
                    (!has_it).then(|| (owner, path.clone()))
                });
                if let Some((owner, _)) = &script
                    && let Ok(current) = state.script_of(*owner)
                    && !current.is_empty()
                {
                    self.step = script.map(|script| Step::Script {
                        job,
                        placed,
                        script,
                    });
                    return None;
                }
                self.finish(job, placed, script, state)
            }
            // Another folder may do.
            Err(error) => {
                job.error = Some(format!("{error:#}"));
                job.answers.clear();
                self.step = Some(Step::Folders(job));
                None
            }
        }
    }

    /// Write everything at once, put it into the scene and show the first new
    /// file.
    fn finish(
        &mut self,
        mut job: Job,
        placed: Vec<Placed>,
        script: Option<(Uuid, AssetPath)>,
        state: &mut EditorState,
    ) -> Option<ImportEvent> {
        if let Err(error) = write(&mut job, &placed, script, state) {
            tracing::error!(error = %format_args!("{error:#}"), "Import failed");
            self.step = Some(Step::Failed(format!("{error:#}")));
            return None;
        }
        let shown = job.addresses(&placed).next().map(|(_, path)| path.clone());
        if let Some(shown) = shown {
            state.asset_browser.reveal(shown);
        }
        self.last.append(&mut job.folders);
        let mut replaced = Vec::new();
        for placed in placed {
            tracing::info!(path = %placed.address, "Imported");
            if placed.replaces {
                replaced.push(placed.address);
            }
        }
        Some(ImportEvent { replaced })
    }

    pub(crate) fn show(
        &mut self,
        ctx: &egui::Context,
        state: &mut EditorState,
        unsaved: impl FnOnce(&EditorState) -> Vec<String>,
    ) -> Option<ImportEvent> {
        match self.step.take()? {
            Step::Folders(mut job) => {
                let in_scene = !matches!(job.place, ImportPlace::Folder(_));
                let empty =
                    job.batch.sources.is_empty() && !(in_scene && !job.batch.present.is_empty());
                let response = Modal::new(Id::new("import")).show(ctx, |ui| {
                    ui.set_width(460.0);
                    ui.heading(if empty { "Nothing to import" } else { "Import" });
                    let field = folder_rows(ui, &mut job, state);
                    let checked = job
                        .folders
                        .values()
                        .try_for_each(|folder| checked_folder(folder).map(drop));
                    if in_scene {
                        scene_rows(ui, &mut job, state);
                    }
                    refused(ui, &job.batch.refused);
                    let error = checked.err().map(|error| error.to_string());
                    if let Some(error) = error.as_ref().or(job.error.as_ref()) {
                        ui.colored_label(ui.visuals().error_fg_color, error);
                    }
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if empty {
                            return (false, ui.button("Close").clicked());
                        }
                        let import = ui.add_enabled(error.is_none(), Button::new("Import"));
                        // Enter on another button or mark belongs to that one.
                        let focused = ui.memory(|memory| memory.focused());
                        let enter = error.is_none()
                            && (focused.is_none() || focused == field)
                            && !egui::Popup::is_any_open(ui.ctx())
                            && ui.input(|input| input.key_pressed(Key::Enter));
                        (import.clicked() || enter, ui.button("Cancel").clicked())
                    })
                    .inner
                });
                let (import, cancel) = response.inner;
                if import {
                    job.error = None;
                    for folder in job.folders.values_mut() {
                        if let Ok(checked) = checked_folder(folder) {
                            *folder = checked;
                        }
                    }
                    let unsaved = unsaved(state);
                    return self.go_on(job, state, unsaved);
                }
                // A popup of the window closes first.
                if !cancel && !response.should_close() {
                    self.step = Some(Step::Folders(job));
                }
                None
            }
            Step::Taken {
                mut job,
                clash,
                mut for_all,
            } => {
                let several = job.batch.sources.len() > 1;
                let response = Modal::new(Id::new("import-taken")).show(ctx, |ui| {
                    ui.set_width(460.0);
                    ui.heading("The name is taken");
                    ui.label(format!("The project already has {}.", clash.taken));
                    ui.weak(format!("Keep Both adds {}.", clash.free));
                    match &clash.replace {
                        Ok(Some(warning)) => {
                            ui.colored_label(ui.visuals().warn_fg_color, *warning);
                        }
                        Ok(None) => {}
                        Err(reason) => {
                            ui.colored_label(ui.visuals().warn_fg_color, reason);
                        }
                    }
                    if several {
                        ui.checkbox(&mut for_all, "Do the same with the other files");
                    }
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        let keep = ui.button("Keep Both");
                        // Enter keeps both: nothing is lost by it.
                        if ui.memory(|memory| memory.focused().is_none()) {
                            keep.request_focus();
                        }
                        let replace = ui.add_enabled(clash.replace.is_ok(), Button::new("Replace"));
                        let answer = if keep.clicked() {
                            Some(Answer::KeepBoth)
                        } else {
                            replace.clicked().then_some(Answer::Replace)
                        };
                        (answer, ui.button("Cancel").clicked())
                    })
                    .inner
                });
                let (answer, cancel) = response.inner;
                if let Some(answer) = answer {
                    job.answers.push(answer);
                    if for_all {
                        job.for_all = Some(answer);
                    }
                    let unsaved = unsaved(state);
                    return self.go_on(job, state, unsaved);
                }
                if !cancel && !response.should_close() {
                    self.step = Some(Step::Taken {
                        job,
                        clash,
                        for_all,
                    });
                }
                None
            }
            Step::Script {
                mut job,
                placed,
                script,
            } => match ask_about_script(ctx, state, script.0, &script.1) {
                Some(true) => self.finish(job, placed, Some(script), state),
                // Nothing is copied yet, so the author can still choose.
                Some(false) => {
                    job.attach = false;
                    job.answers.clear();
                    job.for_all = None;
                    self.step = Some(Step::Folders(job));
                    None
                }
                None => {
                    self.step = Some(Step::Script {
                        job,
                        placed,
                        script,
                    });
                    None
                }
            },
            Step::Failed(error) => {
                let response = Modal::new(Id::new("import-failed")).show(ctx, |ui| {
                    ui.set_max_width(520.0);
                    ui.heading("Nothing was imported");
                    ui.label(&error);
                    ui.add_space(8.0);
                    ui.button("Close").clicked()
                });
                if !response.inner && !response.should_close() {
                    self.step = Some(Step::Failed(error));
                }
                None
            }
        }
    }
}

/// Copy the files and put them into the scene, or leave the project and the
/// scene as they were.
fn write(
    job: &mut Job,
    placed: &[Placed],
    script: Option<(Uuid, AssetPath)>,
    state: &mut EditorState,
) -> Result<()> {
    let (parent, point) = match job.place {
        ImportPlace::Viewport(point) => (None, Some(point)),
        ImportPlace::Hierarchy(parent) => (parent, None),
        ImportPlace::Folder(_) => (None, None),
    };
    let objects: Vec<_> = job
        .addresses(placed)
        .filter(|(kind, _)| job.add && job.answer(*kind, state) == DropAnswer::Takes)
        .map(|(_, path)| path.clone())
        .collect();
    // The scene knows its assets by handles, which go with the old files. The
    // document has their addresses.
    let document = state.scene_document()?;
    let root = state.assets.root().to_owned();
    let mut old = Vec::new();
    let mut new = Vec::new();
    let mut copies = Vec::new();
    for (source, placed) in job.batch.sources.iter_mut().zip(placed) {
        if placed.replaces {
            let address = placed.address.to_string();
            let (folder, name) = split_path(&address);
            let model = source
                .model
                .as_ref()
                .and_then(|_| GltfSource::read(&root.join(folder), name).ok());
            old.push((placed.address.clone(), model));
        }
        // The main file comes first, and the model is in it.
        let mut model = source.model.take();
        for (from, to) in &placed.copies {
            if let Some(address) = to_asset_path(to) {
                new.push((address, model.take()));
            }
            copies.push((from.clone(), to.clone()));
        }
    }
    let copied = copy_set(&root, &copies)?;
    let mut shown = state.show_new_files(new, document.clone());
    if shown.is_ok() && !(objects.is_empty() && script.is_none()) {
        shown = state.add_files(&objects, parent, point, script);
    }
    let Err(error) = shown else {
        return Ok(());
    };
    let restored = copied
        .undo()
        .and_then(|()| state.show_new_files(old, document));
    match restored {
        Ok(()) => Err(error),
        Err(second) => Err(second.context(format!("{error:#}"))),
    }
}

/// What the scene does with the files that were dropped on it.
fn scene_rows(ui: &mut Ui, job: &mut Job, state: &EditorState) {
    let name = |uuid: Uuid| {
        let entity = state.resolve(uuid).ok()?;
        let tag = state.scene().component::<Tag>(entity)?;
        Some(tag.0.clone())
    };
    let answers: Vec<_> = job.kinds().map(|kind| job.answer(kind, state)).collect();
    if answers.contains(&DropAnswer::Takes) {
        let parent = match job.place {
            ImportPlace::Hierarchy(row) => row.and_then(name),
            _ => None,
        };
        ui.horizontal(|ui| {
            ui.checkbox(&mut job.add, "Add to Scene");
            if let Some(parent) = parent {
                ui.weak(format!("under {parent}"));
            }
        });
    }
    let refused = answers.iter().find_map(|answer| match answer {
        DropAnswer::Refuses(reason) => Some(*reason),
        _ => None,
    });
    if let Some(reason) = refused {
        ui.weak(format!("{reason} It is only copied."));
    }
    if let Some(owner) = job.script_owner() {
        let name = name(owner).unwrap_or_else(|| "the object".to_owned());
        ui.checkbox(&mut job.attach, format!("Attach to {name}"));
    }
    for (_, address) in &job.batch.present {
        ui.weak(format!("{address} is in the project already."));
    }
}

/// Returns the field for the name of a new folder, if there is one.
fn folder_rows(ui: &mut Ui, job: &mut Job, state: &EditorState) -> Option<Id> {
    let mut typed = None;
    for (usual, folder) in &mut job.folders {
        let names: Vec<_> = job
            .batch
            .sources
            .iter()
            .filter(|source| source.usual == *usual)
            .map(|source| source.name())
            .collect();
        ui.horizontal(|ui| {
            let shown = match names.as_slice() {
                [name] => name.clone(),
                [name, rest @ ..] => format!("{name} and {} more", rest.len()),
                [] => String::new(),
            };
            ui.add_sized(
                [170.0, ui.spacing().interact_size.y],
                egui::Label::new(shown).truncate(),
            )
            .on_hover_text(names.join("\n"));
            ui.weak("to");
            if job.typed == Some(*usual) {
                let field = ui.add(
                    TextEdit::singleline(folder)
                        .hint_text("Folder")
                        .desired_width(180.0),
                );
                if ui.memory(|memory| memory.focused().is_none()) {
                    field.request_focus();
                }
                typed = Some(field.id);
                return;
            }
            ComboBox::from_id_salt(*usual)
                .width(150.0)
                .selected_text(shown_folder(folder))
                .show_ui(ui, |ui| {
                    let known: Vec<_> = state.asset_browser.folders().collect();
                    // The usual folder is made when it is needed first.
                    if !known.iter().any(|known| known == usual) {
                        ui.selectable_value(folder, (*usual).to_owned(), shown_folder(usual));
                    }
                    for known in known {
                        let text = shown_folder(&known).to_owned();
                        ui.selectable_value(folder, known, text);
                    }
                });
            if ui.button("New Folder").clicked() {
                job.typed = Some(*usual);
                if !folder.is_empty() {
                    folder.push('/');
                }
            }
        });
    }
    typed
}

fn shown_folder(folder: &str) -> &str {
    if folder.is_empty() {
        "the asset folder itself"
    } else {
        folder
    }
}

fn refused(ui: &mut Ui, refused: &[(String, String)]) {
    if refused.is_empty() {
        return;
    }
    ui.add_space(4.0);
    ui.strong("Not imported");
    egui::ScrollArea::vertical()
        .max_height(200.0)
        .show(ui, |ui| {
            for (name, reason) in refused {
                ui.label(format!("{name}: {reason}."));
            }
        });
}
