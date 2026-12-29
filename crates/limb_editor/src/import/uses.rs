//! Whether a file of the project may be replaced: what the editor has open
//! and which parts of a model the project uses. Scenes name a mesh, a material
//! and a skeleton by their numbers, so a new model must have them too.

use std::{collections::BTreeSet, fmt, fs, path::Path};

use limb_assets::{AssetPath, GltfSource, gltf_parts};
use limb_scene::SceneFile;
use ron::Value;

use super::{Names, Source};
use crate::state::EditorState;

const PARTS_CHANGED: &str = "The meshes or the materials of this model are not the same as \
     before. Objects refer to them by number, so look at those objects after this.";

/// What the editor holds at the moment.
pub(crate) struct Opened {
    scene: Option<AssetPath>,
    document: SceneFile,
    /// Files with edits that are not on the disk yet.
    unsaved: Vec<String>,
    /// Every scene, prefab, script and other text of the project.
    texts: Vec<AssetPath>,
}

impl Opened {
    pub(crate) fn new(state: &mut EditorState, unsaved: Vec<String>) -> anyhow::Result<Self> {
        state.finish_edit()?;
        state.asset_browser.refresh();
        Ok(Self {
            scene: state.scene_path().cloned(),
            document: state.scene_document()?,
            unsaved,
            texts: state.asset_browser.texts(),
        })
    }
}

/// A part of a model that something refers to by its number.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Part {
    /// Such as `mesh0.0`.
    Label(String),
    Skin {
        skin: usize,
        node: usize,
    },
}

impl fmt::Display for Part {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Label(label) => f.write_str(label),
            Self::Skin { skin, node } => write!(f, "skeleton {skin} at node {node}"),
        }
    }
}

impl Part {
    fn is_in(&self, model: &GltfSource) -> bool {
        match self {
            Self::Label(label) => model.has_part(label),
            Self::Skin { skin, node } => model.has_skin(*skin, *node),
        }
    }
}

/// May the file `old` of the project give way to `source`? Returns what the
/// author should know, or why it may not.
pub(super) fn replaceable(
    source: &Source,
    old: &str,
    names: &Names<'_>,
    opened: &Opened,
) -> Result<Option<&'static str>, String> {
    let same = |other: &str| other.to_lowercase() == old.to_lowercase();
    if names.is_planned(old) {
        return Err("Another file of this import has the same name.".into());
    }
    if !names.root.join(old).is_file() {
        return Err(format!("{old} is not a file."));
    }
    if opened
        .scene
        .as_ref()
        .is_some_and(|scene| same(&scene.to_string()))
    {
        return Err(format!(
            "{old} is open in Viewport, so it cannot be replaced."
        ));
    }
    if opened.unsaved.iter().any(|unsaved| same(unsaved)) {
        return Err(format!(
            "{old} has unsaved changes in the editor, so it cannot be replaced."
        ));
    }
    let Some(model) = &source.model else {
        return Ok(None);
    };
    if let Some((part, place)) = missing(model, old, names.root, opened)? {
        return Err(format!(
            "It cannot be replaced: {place} uses {part} of this model, and the new file has none."
        ));
    }
    let folder = source.path.parent().unwrap_or(Path::new(""));
    let parts = |root: &Path, file: &str| {
        let parts = gltf_parts(root, &file.parse().ok()?).ok()?;
        let numbered = parts.meshes.into_iter().chain(parts.materials);
        Some(
            numbered
                .map(|(path, name)| (path.rsplit('#').next().unwrap_or_default().to_owned(), name))
                .collect::<Vec<_>>(),
        )
    };
    let changed = parts(names.root, old) != parts(folder, &source.name());
    Ok(changed.then_some(PARTS_CHANGED))
}

/// A part that something in the project uses and the new model lacks.
fn missing(
    model: &GltfSource,
    old: &str,
    root: &Path,
    opened: &Opened,
) -> Result<Option<(Part, String)>, String> {
    let file = old.to_lowercase();
    let mut used = BTreeSet::new();
    for entity in &opened.document.entities {
        for (component, value) in &entity.components {
            component_uses(component, value, &file, &mut used);
        }
    }
    let lost = |used: BTreeSet<Part>| used.into_iter().find(|part| !part.is_in(model));
    if let Some(part) = lost(used) {
        return Ok(Some((part, "the open scene".into())));
    }
    for path in &opened.texts {
        let path = path.to_string();
        let text = fs::read(root.join(&path)).map_err(|error| {
            format!(
                "It cannot be replaced: {path} may use this model and cannot be read ({error})."
            )
        })?;
        let text = String::from_utf8_lossy(&text);
        // Most texts have no model in them.
        if !text.to_ascii_lowercase().contains(".gl") {
            continue;
        }
        let mut used = BTreeSet::new();
        match ron::from_str::<Value>(&text) {
            Ok(value) if path.ends_with(".ron") => uses(&value, &file, &mut used),
            _ => text_uses(&text, &file, &mut used),
        }
        if let Some(part) = lost(used) {
            return Ok(Some((part, path)));
        }
    }
    Ok(None)
}

fn uses(value: &Value, file: &str, found: &mut BTreeSet<Part>) {
    match value {
        Value::String(text) => {
            if let Some((path, label)) = text.split_once('#')
                && path.replace('\\', "/").to_lowercase() == file
            {
                found.insert(Part::Label(label.to_owned()));
            }
        }
        Value::Option(Some(value)) => uses(value, file, found),
        Value::Seq(values) => values.iter().for_each(|value| uses(value, file, found)),
        Value::Map(map) => {
            for (key, value) in map.iter() {
                match key {
                    Value::String(key) => component_uses(key, value, file, found),
                    _ => uses(value, file, found),
                }
            }
        }
        _ => {}
    }
}

/// An animated object names the file and the two numbers apart.
fn component_uses(name: &str, value: &Value, file: &str, found: &mut BTreeSet<Part>) {
    uses(value, file, found);
    if name != "Animator" {
        return;
    }
    let Value::Map(map) = value else {
        return;
    };
    let field = |name: &str| {
        map.iter().find_map(|(key, value)| {
            matches!(key, Value::String(key) if key == name).then_some(value)
        })
    };
    let model = match field("model") {
        Some(Value::Option(Some(model))) => Some(model.as_ref()),
        model => model,
    };
    let number = |name: &str| field(name)?.clone().into_rust::<usize>().ok();
    if let (Some(Value::String(model)), Some(skin), Some(node)) =
        (model, number("skin"), number("node"))
        && model.replace('\\', "/").to_lowercase() == file
    {
        found.insert(Part::Skin { skin, node });
    }
}

/// The same in a script, where an address is a plain text.
fn text_uses(text: &str, file: &str, found: &mut BTreeSet<Part>) {
    let text = text.to_lowercase();
    for (at, _) in text.match_indices(file) {
        if let Some(label) = text[at + file.len()..].strip_prefix('#') {
            let end = label
                .find(|char: char| !char.is_ascii_alphanumeric() && char != '.')
                .unwrap_or(label.len());
            found.insert(Part::Label(label[..end].to_owned()));
        }
    }
}
