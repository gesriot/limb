//! Files from outside the project: which of them can be copied, where they go
//! and what happens when a name is taken.

use std::{
    collections::BTreeSet,
    fs, io,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use limb_assets::{AssetError, AssetPath, GltfSource};

use crate::{
    asset_browser::{AssetKind, supported_extension, to_asset_path},
    inspector::items,
};

mod uses;
mod window;

pub(crate) use uses::Opened;
use uses::replaceable;
pub(crate) use window::{ImportDialog, ImportPlace};

const MARKERS: &str = ".markers.ron";
const PROPS: &str = ".props.ron";

/// The folder that files of a kind go to. Other kinds are not imported.
fn usual_folder(kind: AssetKind, name: &str) -> Option<&'static str> {
    Some(match kind {
        AssetKind::Model => "models",
        AssetKind::Script => "scripts",
        AssetKind::Audio => "audio",
        AssetKind::Image if name.to_ascii_lowercase().ends_with(".hdr") => "hdr",
        AssetKind::Image => "textures",
        AssetKind::Prefab => "prefabs",
        AssetKind::Dialogue => "dialogues",
        AssetKind::Topics => "topics",
        AssetKind::Blueprint => "blueprints",
        AssetKind::Schedule => "schedules",
        AssetKind::Item => "items",
        AssetKind::Scene => "scenes",
        AssetKind::Data => return None,
    })
}

/// A file from outside with everything that goes along with it.
pub(crate) struct Source {
    path: PathBuf,
    kind: AssetKind,
    usual: &'static str,
    /// The name without the suffix that tells the kind.
    stem: String,
    suffix: String,
    /// The suffix of the file beside it that belongs to it.
    companion: Option<&'static str>,
    model: Option<GltfSource>,
}

/// What a path from outside turned out to be.
enum Found {
    New(Box<Source>),
    /// It is a file of this project already.
    Present(AssetKind, AssetPath),
}

/// Files that were chosen or dropped together.
#[derive(Default)]
pub(crate) struct Batch {
    sources: Vec<Source>,
    present: Vec<(AssetKind, AssetPath)>,
    /// The names of the files that cannot be imported, and why.
    refused: Vec<(String, String)>,
}

/// One source and its place in the project.
#[derive(Debug)]
struct Placed {
    address: AssetPath,
    /// From where, and to which path below the asset folder.
    copies: Vec<(PathBuf, PathBuf)>,
    replaces: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Answer {
    KeepBoth,
    Replace,
}

/// The name of a source is taken.
#[derive(Debug)]
struct Clash {
    /// What has the name.
    taken: String,
    /// The name for Keep Both.
    free: AssetPath,
    /// What the author should know before Replace, or why there is none.
    replace: Result<Option<&'static str>, String>,
}

enum Settled {
    Placed(Vec<Placed>),
    Asks(Clash),
}

/// Files that another program holds over the window or has just let go there.
pub(crate) struct OutsideFiles {
    pub(crate) paths: Vec<PathBuf>,
    pub(crate) dropped: bool,
}

impl OutsideFiles {
    pub(crate) fn over(ctx: &egui::Context) -> Option<Self> {
        // egui may lay out a frame twice; the files are dropped in the first pass.
        let first_pass = ctx.current_pass_index() == 0;
        ctx.input(|input| {
            let dropped: Vec<_> = input
                .raw
                .dropped_files
                .iter()
                .map(|file| file.path().to_owned())
                .collect();
            if !dropped.is_empty() {
                return first_pass.then_some(Self {
                    paths: dropped,
                    dropped: true,
                });
            }
            let held = input.raw.hovered_files.iter();
            let held: Vec<_> = held.filter_map(|file| file.path.clone()).collect();
            (!held.is_empty()).then_some(Self {
                paths: held,
                dropped: false,
            })
        })
    }
}

/// Kinds that a file can have without being read, for a mark under the cursor.
pub(crate) fn may_be_imported(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            supported_extension(Path::new(name))
                && ![MARKERS, PROPS, ".terrain.ron"]
                    .iter()
                    .any(|suffix| name.to_ascii_lowercase().ends_with(suffix))
        })
        && !path.is_dir()
}

impl Batch {
    /// Look at every file and read the models. Nothing is written.
    fn read(paths: &[PathBuf], root: &Path) -> Self {
        let mut batch = Self::default();
        for path in paths {
            match read(path, root) {
                Ok(Found::New(source)) => batch.sources.push(*source),
                Ok(Found::Present(kind, address)) => batch.present.push((kind, address)),
                Err(error) => {
                    let name = path.file_name().unwrap_or(path.as_os_str());
                    batch
                        .refused
                        .push((name.to_string_lossy().into_owned(), format!("{error:#}")));
                }
            }
        }
        // A model is often chosen together with its own pictures and buffers.
        let own: BTreeSet<PathBuf> = batch
            .sources
            .iter()
            .flat_map(|source| source.copies("", &source.stem, &source.suffix).skip(1))
            .filter_map(|(file, _)| file.canonicalize().ok())
            .collect();
        let is_own = |path: &Path| path.canonicalize().is_ok_and(|path| own.contains(&path));
        batch.sources.retain(|source| !is_own(&source.path));
        let own_names: BTreeSet<_> = paths
            .iter()
            .filter(|path| is_own(path))
            .filter_map(|path| Some(path.file_name()?.to_string_lossy().into_owned()))
            .collect();
        batch.refused.retain(|(name, _)| !own_names.contains(name));
        batch
    }
}

fn read(path: &Path, root: &Path) -> Result<Found> {
    let metadata = fs::metadata(path).context("it cannot be read")?;
    ensure!(
        !metadata.is_dir(),
        "a folder is not imported as a whole; open it and take the files inside"
    );
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .context("its name cannot be the path of an asset; rename it")?;
    if supported_extension(Path::new(name))
        && let (Ok(root), Ok(file)) = (root.canonicalize(), path.canonicalize())
        && let Ok(relative) = file.strip_prefix(&root)
        && let Some(address) = to_asset_path(relative)
    {
        let kind = AssetKind::of(&root, &address);
        return Ok(Found::Present(kind, address));
    }
    let lower = name.to_ascii_lowercase();
    let address = (!name.starts_with('.') && !name.contains(['#', '\\', ':']))
        .then(|| name.parse::<AssetPath>().ok())
        .flatten()
        .context(
            "its name cannot be the path of an asset: no # \\ or : and no dot in front; rename it",
        )?;
    let folder = path.parent().context("it is not in a folder")?;
    let kind = if lower.ends_with(".item.ron") {
        AssetKind::Item
    } else {
        AssetKind::of(folder, &address)
    };
    let usual = usual_folder(kind, name)
        .filter(|_| supported_extension(Path::new(name)))
        .with_context(|| unsupported(&lower))?;
    let (stem, suffix) = split_name(name);
    let model = (kind == AssetKind::Model)
        .then(|| GltfSource::read(folder, name).map_err(|error| explain(error, folder)))
        .transpose()?;
    let companion = match kind {
        AssetKind::Model => Some(MARKERS),
        AssetKind::Script => Some(PROPS),
        _ => None,
    }
    .filter(|suffix| folder.join(format!("{stem}{suffix}")).is_file());
    Ok(Found::New(Box::new(Source {
        path: path.to_owned(),
        kind,
        usual,
        stem: stem.to_owned(),
        suffix: suffix.to_owned(),
        companion,
        model,
    })))
}

fn unsupported(name: &str) -> String {
    if name.ends_with(MARKERS) || name.ends_with(PROPS) {
        return "it comes along with its model or script; import that file".into();
    }
    let extension = Path::new(name)
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default();
    if matches!(extension, "fbx" | "obj" | "blend") {
        return format!(
            "Limb does not read .{extension}; open it in Blender and export it as .glb \
             (File → Export → glTF 2.0)"
        );
    }
    "Limb imports .glb, .gltf, .luau, .wav, .ogg, .png, .jpg, .jpeg and .hdr, and its own \
     scenes, prefabs, dialogues, topics, blueprints, schedules and items (.ron)"
        .into()
}

/// Say which file of a model is missing or in a wrong place.
fn explain(error: AssetError, folder: &Path) -> anyhow::Error {
    let shown = |path: &Path| {
        let folder = folder.canonicalize().unwrap_or_else(|_| folder.to_owned());
        path.strip_prefix(folder)
            .unwrap_or(path)
            .display()
            .to_string()
    };
    match &error {
        AssetError::GltfOutsideRoot(path) => anyhow::anyhow!(
            "it uses {}, which is outside its own folder; export it again with all its files \
             in one folder, or as one .glb",
            shown(path)
        ),
        AssetError::GltfIo { path, source } if source.kind() == io::ErrorKind::NotFound => {
            anyhow::anyhow!("its file {} is missing", shown(path))
        }
        _ => anyhow::Error::new(error).context("the model cannot be read"),
    }
}

/// `guard.prefab.ron` is `guard` and `.prefab.ron`.
fn split_name(name: &str) -> (&str, &str) {
    let lower = name.to_ascii_lowercase();
    let at = [
        ".prefab.ron",
        ".dialogue.ron",
        ".topics.ron",
        ".bp.ron",
        ".item.ron",
        ".schedule.ron",
    ]
    .iter()
    .find(|suffix| lower.ends_with(**suffix))
    .map(|suffix| name.len() - suffix.len())
    .or_else(|| name.rfind('.'))
    .unwrap_or(name.len());
    name.split_at(at)
}

fn join(folder: &str, name: &str) -> String {
    if folder.is_empty() {
        name.to_owned()
    } else {
        format!("{folder}/{name}")
    }
}

fn split_path(path: &str) -> (&str, &str) {
    path.rsplit_once('/').unwrap_or(("", path))
}

impl Source {
    fn name(&self) -> String {
        format!("{}{}", self.stem, self.suffix)
    }

    /// A model of several files gets a folder with its name, so that the
    /// files of two models do not mix.
    fn has_own_folder(&self) -> bool {
        self.model.as_ref().is_some_and(|model| {
            self.suffix.eq_ignore_ascii_case(".gltf") || !model.files().is_empty()
        })
    }

    /// The folder for the files of a source that was put into `folder`.
    fn home(&self, folder: &str, stem: &str) -> String {
        let (_, last) = split_path(folder);
        // An author may have made that folder already, and opened it.
        if self.has_own_folder() && last.to_lowercase() != stem.to_lowercase() {
            join(folder, stem)
        } else {
            folder.to_owned()
        }
    }

    /// Where from and where to, the main file first.
    fn copies<'a>(
        &'a self,
        home: &'a str,
        stem: &'a str,
        suffix: &'a str,
    ) -> impl Iterator<Item = (PathBuf, String)> + 'a {
        let folder = self.path.parent().unwrap_or(Path::new(""));
        let companion = self.companion.map(|companion| {
            let from = folder.join(format!("{}{companion}", self.stem));
            (from, join(home, &format!("{stem}{companion}")))
        });
        let parts = self.model.iter().flat_map(GltfSource::files);
        [(self.path.clone(), join(home, &format!("{stem}{suffix}")))]
            .into_iter()
            .chain(companion)
            .chain(parts.map(move |part| (folder.join(part), join(home, part))))
    }
}

/// Is a folder that the author typed one that assets can be in?
fn checked_folder(folder: &str) -> Result<String> {
    let folder = folder.trim().trim_matches('/');
    for part in folder.split('/').filter(|_| !folder.is_empty()) {
        ensure!(
            part.trim() == part
                && !part.is_empty()
                && !part.starts_with('.')
                && !part.contains(['#', '\\', ':', '*', '?', '"', '<', '>', '|']),
            "A folder name cannot be empty, start with a dot or contain # \\ : * ? \" < > |."
        );
    }
    Ok(folder.to_owned())
}

/// What there is at a path, with its own letters: `Hero.glb` and `hero.glb`
/// are one file on Windows and macOS, so they are one name everywhere.
fn find(root: &Path, relative: &str) -> Result<Option<String>> {
    let mut found = String::new();
    for part in relative.split('/').filter(|_| !relative.is_empty()) {
        let folder = root.join(&found);
        let entries = match fs::read_dir(&folder) {
            Ok(entries) => entries,
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) =>
            {
                return Ok(None);
            }
            Err(error) => {
                return Err(error).with_context(|| format!("reading {}", folder.display()));
            }
        };
        let wanted = part.to_lowercase();
        let mut here = None;
        for entry in entries {
            let name = entry
                .with_context(|| format!("reading {}", folder.display()))?
                .file_name();
            if name == part {
                here = Some(part.to_owned());
                break;
            }
            if let Some(name) = name.to_str()
                && name.to_lowercase() == wanted
            {
                here = Some(name.to_owned());
            }
        }
        let here = match here {
            Some(here) => here,
            // The disk may know the name by yet another spelling.
            None if folder.join(part).try_exists().unwrap_or(false) => part.to_owned(),
            None => return Ok(None),
        };
        found = join(&found, &here);
    }
    Ok(Some(found))
}

/// The names of the project, with those that this import is about to add.
struct Names<'a> {
    root: &'a Path,
    planned: BTreeSet<String>,
}

impl Names<'_> {
    fn plan(&mut self, placed: &Placed) {
        for (_, to) in &placed.copies {
            let to = to.to_string_lossy().replace('\\', "/").to_lowercase();
            let mut path = to.as_str();
            while !path.is_empty() {
                self.planned.insert(path.to_owned());
                path = split_path(path).0;
            }
        }
    }

    fn is_planned(&self, path: &str) -> bool {
        self.planned.contains(&path.to_lowercase())
    }

    fn taken(&self, path: &str) -> Result<Option<String>> {
        if self.is_planned(path) {
            return Ok(Some(path.to_owned()));
        }
        find(self.root, path)
    }

    /// The first name in the project that a source would meet.
    fn in_the_way(&self, source: &Source, folder: &str, stem: &str) -> Result<Option<String>> {
        let home = source.home(folder, stem);
        if home != folder
            && let Some(taken) = self.taken(&home)?
        {
            return Ok(Some(taken));
        }
        for (_, to) in source.copies(&home, stem, &source.suffix) {
            if let Some(taken) = self.taken(&to)? {
                return Ok(Some(taken));
            }
        }
        Ok(None)
    }
}

/// Find a place for every source. The answers belong to the taken names, in
/// their order; the first one without an answer is a question.
fn settle(
    sources: &[Source],
    folder: impl Fn(&Source) -> String,
    answers: &[Answer],
    for_all: Option<Answer>,
    root: &Path,
    opened: &Opened,
) -> Result<Settled> {
    let mut names = Names {
        root,
        planned: BTreeSet::new(),
    };
    let mut answers = answers.iter().copied();
    let mut all = Vec::with_capacity(sources.len());
    for source in sources {
        let chosen = folder(source);
        let folder = find(root, &chosen)?.unwrap_or(chosen);
        let address = |stem: &str| -> Result<AssetPath> {
            let home = source.home(&folder, stem);
            let address: AssetPath = join(&home, &format!("{stem}{}", source.suffix)).parse()?;
            ensure!(
                source.kind != AssetKind::Item || items::is_item(&address),
                "{}: an item belongs in the items folder, and its name has only ASCII letters, \
                 digits, _ and -",
                source.name()
            );
            Ok(address)
        };
        let copies = |home: &str, stem: &str, suffix: &str| -> Vec<(PathBuf, PathBuf)> {
            source
                .copies(home, stem, suffix)
                .map(|(from, to)| (from, to.into()))
                .collect()
        };
        let mut placed = Placed {
            address: address(&source.stem)?,
            copies: copies(
                &source.home(&folder, &source.stem),
                &source.stem,
                &source.suffix,
            ),
            replaces: false,
        };
        if let Some(taken) = names.in_the_way(source, &folder, &source.stem)? {
            let mut free = None;
            for number in 2..10_000 {
                let stem = format!("{}_{number}", source.stem);
                if names.in_the_way(source, &folder, &stem)?.is_none() {
                    free = Some(stem);
                    break;
                }
            }
            let free = free.context("no free name is left")?;
            let old = names.taken(&placed.address.to_string())?;
            let replace = match &old {
                Some(old) => replaceable(source, old, &names, opened),
                None => Err(format!("{taken} is something else.")),
            };
            let answer = answers.next().or(match for_all {
                // A warning is for the author to read.
                Some(Answer::Replace) if replace != Ok(None) => None,
                answer => answer,
            });
            match (answer, &old) {
                (None, _) => {
                    return Ok(Settled::Asks(Clash {
                        taken: old.clone().unwrap_or(taken),
                        free: address(&free)?,
                        replace,
                    }));
                }
                (Some(Answer::Replace), Some(old)) if replace.is_ok() => {
                    // The file keeps the letters that the scenes know it by.
                    let (home, name) = split_path(old);
                    let (stem, suffix) = split_name(name);
                    placed = Placed {
                        address: old.parse()?,
                        copies: copies(home, stem, suffix),
                        replaces: true,
                    };
                }
                _ => {
                    placed = Placed {
                        address: address(&free)?,
                        copies: copies(&source.home(&folder, &free), &free, &source.suffix),
                        replaces: false,
                    };
                }
            }
        }
        names.plan(&placed);
        all.push(placed);
    }
    Ok(Settled::Placed(all))
}

#[cfg(test)]
mod tests;
