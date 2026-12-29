//! The window of an import: where the files go, what to do about a taken
//! name, and what could not be imported.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use egui::{Button, ComboBox, Id, Key, Modal, TextEdit, Ui};
use limb_assets::AssetPath;

use super::{Answer, Batch, Clash, Opened, Placed, Settled, checked_folder, settle};
use crate::{asset_browser::to_asset_path, document_files::copy_set, state::EditorState};

/// Files that wait for an answer. Nothing of them is in the project yet.
struct Job {
    batch: Batch,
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
    Failed {
        title: &'static str,
        error: String,
    },
}

/// The files that an import has replaced.
pub(crate) struct ImportEvent {
    pub(crate) replaced: Vec<AssetPath>,
}

#[derive(Default)]
pub(crate) struct ImportDialog {
    step: Option<Step>,
}

impl ImportDialog {
    pub(crate) fn is_open(&self) -> bool {
        self.step.is_some()
    }

    /// Copy files into a folder of the project. The asset folder itself holds
    /// only folders, so there the author is asked.
    pub(crate) fn start(
        &mut self,
        paths: &[PathBuf],
        folder: &Path,
        state: &mut EditorState,
        unsaved: Vec<String>,
    ) -> Option<ImportEvent> {
        let batch = Batch::read(paths, state.assets.root());
        for (name, reason) in &batch.refused {
            tracing::warn!(file = %name, "Not imported: {reason}");
        }
        let folder = folder
            .components()
            .map(|part| part.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/");
        let folders = batch
            .sources
            .iter()
            .map(|source| {
                let to = if folder.is_empty() {
                    source.usual.to_owned()
                } else {
                    folder.clone()
                };
                (source.usual, to)
            })
            .collect();
        let ask = !batch.refused.is_empty() || folder.is_empty() && !batch.sources.is_empty();
        let job = Job {
            batch,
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
            Ok(Settled::Placed(placed)) => self.finish(job, placed, state),
            // Another folder may do.
            Err(error) => {
                job.error = Some(format!("{error:#}"));
                job.answers.clear();
                self.step = Some(Step::Folders(job));
                None
            }
        }
    }

    /// Write everything at once and show the first new file.
    fn finish(
        &mut self,
        job: Job,
        placed: Vec<Placed>,
        state: &mut EditorState,
    ) -> Option<ImportEvent> {
        let copies: Vec<_> = placed
            .iter()
            .flat_map(|placed| placed.copies.iter().cloned())
            .collect();
        if let Err(error) = copy_set(state.assets.root(), &copies) {
            self.fail("Nothing was imported", &error);
            return None;
        }
        let shown = placed
            .first()
            .map(|placed| &placed.address)
            .or(job.batch.present.first());
        if let Some(shown) = shown {
            state.asset_browser.reveal(shown.clone());
        }
        let mut replaced = Vec::new();
        let mut files = Vec::new();
        for (source, placed) in job.batch.sources.into_iter().zip(placed) {
            tracing::info!(path = %placed.address, "Imported");
            // The main file comes first, and the model is in it.
            let mut model = source.model;
            for (_, to) in &placed.copies {
                if let Some(address) = to_asset_path(to) {
                    files.push((address, model.take()));
                }
            }
            if placed.replaces {
                replaced.push(placed.address);
            }
        }
        if let Err(error) = state.show_new_files(files) {
            self.fail(
                "The files are in the project, but the open scene cannot show them",
                &error,
            );
        }
        Some(ImportEvent { replaced })
    }

    fn fail(&mut self, title: &'static str, error: &anyhow::Error) {
        tracing::error!(error = %format_args!("{error:#}"), "{title}");
        self.step = Some(Step::Failed {
            title,
            error: format!("{error:#}"),
        });
    }

    pub(crate) fn show(
        &mut self,
        ctx: &egui::Context,
        state: &mut EditorState,
        unsaved: impl FnOnce(&EditorState) -> Vec<String>,
    ) -> Option<ImportEvent> {
        match self.step.take()? {
            Step::Folders(mut job) => {
                let empty = job.batch.sources.is_empty();
                let response = Modal::new(Id::new("import")).show(ctx, |ui| {
                    ui.set_width(460.0);
                    ui.heading(if empty { "Nothing to import" } else { "Import" });
                    folder_rows(ui, &mut job, state);
                    let checked = job
                        .folders
                        .values()
                        .try_for_each(|folder| checked_folder(folder).map(drop));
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
                        let enter = error.is_none()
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
            Step::Failed { title, error } => {
                let response = Modal::new(Id::new("import-failed")).show(ctx, |ui| {
                    ui.set_max_width(520.0);
                    ui.heading(title);
                    ui.label(&error);
                    ui.add_space(8.0);
                    ui.button("Close").clicked()
                });
                if !response.inner && !response.should_close() {
                    self.step = Some(Step::Failed { title, error });
                }
                None
            }
        }
    }
}

fn folder_rows(ui: &mut Ui, job: &mut Job, state: &EditorState) {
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
