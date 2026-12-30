use std::{
    fs,
    hash::{DefaultHasher, Hasher},
    io,
    io::Write,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use ron::ser::PrettyConfig;
use serde::{Deserialize, Serialize};
use tempfile::NamedTempFile;

use crate::{GameSnapshot, GameplayError};

const SAVE_VERSION: u32 = 5;
const SLOT_PREFIX: &str = "slot-";
const SLOT_EXTENSION: &str = ".ron";
/// Copies of files that a save has replaced without being able to read them.
/// The name must not look like a slot.
const BACKUP_PREFIX: &str = "backup-";

/// The slot format reuses the regular SceneFile structure for each scene.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SlotFile<Snapshot> {
    version: u32,
    project_id: String,
    label: Option<String>,
    saved_at: u64,
    world: Snapshot,
}

#[cfg(any(test, feature = "test-reads"))]
thread_local! {
    static DECODED_HERE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How many slots this thread has decoded. Tests show with it that a frame
/// never waits for this work, on a machine of any speed.
#[cfg(any(test, feature = "test-reads"))]
#[doc(hidden)]
pub fn slots_decoded_on_this_thread() -> usize {
    DECODED_HERE.get()
}

/// Enough to tell why a slot cannot be read when the rest has another format.
#[derive(Deserialize)]
struct SlotHeader {
    version: u32,
    project_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SaveInfo {
    pub slot: String,
    pub label: Option<String>,
    /// Milliseconds since the Unix epoch (UTC).
    pub saved_at: u64,
    pub scene: String,
}

/// A slot that can be loaded.
#[derive(Clone, Debug)]
pub(crate) struct SavedSlot {
    pub(crate) info: SaveInfo,
    /// Recognizes these contents without decoding them again.
    pub(crate) contents: u64,
}

pub(crate) struct Replaced {
    pub(crate) slot: SavedSlot,
    pub(crate) backup: Option<PathBuf>,
}

/// Changes whenever somebody writes the file in an ordinary way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FileStamp {
    length: u64,
    modified: Option<SystemTime>,
}

#[derive(Clone, Debug)]
pub struct SlotStore {
    root: PathBuf,
    project_id: String,
}

/// The public slot name is not a path or a platform-dependent filename.
pub fn validate_slot(slot: &str) -> Result<(), GameplayError> {
    if !(1..=64).contains(&slot.len())
        || !slot.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'_' | b'-')
        })
    {
        return Err(GameplayError::InvalidSlot(slot.to_owned()));
    }
    Ok(())
}

impl SlotStore {
    pub fn new(root: PathBuf, project_id: String) -> Self {
        Self { root, project_id }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Replace the slot atomically. A file that cannot be loaded is copied
    /// aside first, byte for byte; without that copy it is not replaced.
    pub fn save(
        &self,
        slot: &str,
        label: Option<&str>,
        snapshot: &GameSnapshot,
    ) -> Result<(), GameplayError> {
        self.replace(slot, label, snapshot, None).map(drop)
    }

    /// `known` are contents that have already been read successfully.
    pub(crate) fn replace(
        &self,
        slot: &str,
        label: Option<&str>,
        snapshot: &GameSnapshot,
        known: Option<u64>,
    ) -> Result<Replaced, GameplayError> {
        let path = self.slot_path(slot)?;
        snapshot.validate()?;

        // The conversion saturates only for clocks more than 500 million
        // years past the epoch. It avoids unneeded integer-width assumptions.
        let saved_at = SystemTime::now()
            .duration_since(UNIX_EPOCH)?
            .as_millis()
            .try_into()
            .unwrap_or(u64::MAX);
        let mut encoded = ron::ser::to_string_pretty(
            &SlotFile {
                version: SAVE_VERSION,
                project_id: self.project_id.clone(),
                label: label.map(str::to_owned),
                saved_at,
                world: snapshot,
            },
            PrettyConfig::default().new_line("\n"),
        )
        .map_err(|source| GameplayError::Encode {
            path: path.clone(),
            source,
        })?;
        encoded.push('\n');

        if !self.check_directory()? {
            fs::create_dir_all(&self.root)
                .map_err(|source| GameplayError::write(&self.root, source))?;
            self.check_directory()?;
        }
        Self::check_slot_file(&path)?;
        let temporary = self
            .temporary(encoded.as_bytes())
            .map_err(|source| GameplayError::write(&path, source))?;
        let backup = self.protect(slot, &path, saved_at, known)?;
        put_in_place(temporary, &path, backup.as_deref())?;
        Ok(Replaced {
            slot: SavedSlot {
                info: SaveInfo {
                    slot: slot.to_owned(),
                    label: label.map(str::to_owned),
                    saved_at,
                    scene: snapshot.active_scene.clone(),
                },
                contents: fingerprint(encoded.as_bytes()),
            },
            backup,
        })
    }

    fn temporary(&self, contents: &[u8]) -> io::Result<NamedTempFile> {
        let mut file = NamedTempFile::new_in(&self.root)?;
        file.write_all(contents)?;
        file.as_file().sync_all()?;
        Ok(file)
    }

    /// Look at the file that is about to be replaced, whatever was known about
    /// it before. Returns the copy, if one was needed.
    fn protect(
        &self,
        slot: &str,
        path: &Path,
        now: u64,
        known: Option<u64>,
    ) -> Result<Option<PathBuf>, GameplayError> {
        let contents = match Self::read_contents(path) {
            Ok(contents) => contents,
            Err(GameplayError::MissingSlot(_)) => return Ok(None),
            Err(error) => return Err(error),
        };
        if known == Some(fingerprint(&contents)) {
            return Ok(None);
        }
        let Err(problem) = self.decode(path, &contents) else {
            return Ok(None);
        };
        let failed = |source| GameplayError::SaveBackup {
            path: path.to_owned(),
            source,
        };
        let mut copy = self.temporary(&contents).map_err(failed)?;
        let mut number = 1;
        loop {
            let suffix = if number == 1 {
                String::new()
            } else {
                format!("-{number}")
            };
            let backup = self.root.join(format!(
                "{BACKUP_PREFIX}{slot}-{now}{suffix}{SLOT_EXTENSION}"
            ));
            match copy.persist_noclobber(&backup) {
                Ok(_) => {
                    tracing::warn!(
                        path = %path.display(), backup = %backup.display(), %problem,
                        "Replacing a save slot that cannot be loaded; its copy is kept"
                    );
                    return Ok(Some(backup));
                }
                Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => {
                    copy = error.file;
                    number += 1;
                }
                Err(error) => return Err(failed(error.error)),
            }
        }
    }

    pub fn load(&self, slot: &str) -> Result<GameSnapshot, GameplayError> {
        let path = self.slot_path(slot)?;
        self.check_directory()?;
        self.read_file(&path).map(|(save, _)| save.world)
    }

    /// Names of the files that look like slots, whatever they hold.
    pub(crate) fn slots(&self) -> Result<Vec<String>, GameplayError> {
        let mut slots = Vec::new();
        if !self.check_directory()? {
            return Ok(slots);
        }
        let failed = |source| GameplayError::io(&self.root, source);
        for entry in fs::read_dir(&self.root).map_err(failed)? {
            let name = entry.map_err(failed)?.file_name();
            if let Some(slot) = name.to_str().and_then(slot_name)
                && validate_slot(slot).is_ok()
            {
                slots.push(slot.to_owned());
            }
        }
        Ok(slots)
    }

    pub(crate) fn stamp(&self, slot: &str) -> Option<FileStamp> {
        let metadata = fs::symlink_metadata(self.slot_path(slot).ok()?).ok()?;
        Some(FileStamp {
            length: metadata.len(),
            modified: metadata.modified().ok(),
        })
    }

    pub(crate) fn check(&self, slot: &str) -> Result<SavedSlot, GameplayError> {
        let (save, contents) = self.read_file(&self.slot_path(slot)?)?;
        Ok(SavedSlot {
            info: save.info(slot),
            contents,
        })
    }

    pub fn list(&self) -> Result<Vec<SaveInfo>, GameplayError> {
        let mut entries = Vec::new();
        if !self.check_directory()? {
            return Ok(entries);
        }
        for entry in
            fs::read_dir(&self.root).map_err(|source| GameplayError::io(&self.root, source))?
        {
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) => {
                    tracing::warn!(directory = %self.root.display(), %error, "Could not list save entry");
                    continue;
                }
            };
            let file_name = entry.file_name();
            let Some(slot) = file_name.to_str().and_then(slot_name) else {
                continue;
            };
            let path = entry.path();
            match validate_slot(slot).and_then(|()| self.read_file(&path)) {
                Ok((save, _)) => entries.push(save.info(slot)),
                Err(error) => {
                    tracing::warn!(path = %path.display(), error = %error, "Skipping invalid save slot");
                }
            }
        }
        newest_first(&mut entries);
        Ok(entries)
    }

    pub fn delete(&self, slot: &str) -> Result<(), GameplayError> {
        let path = self.slot_path(slot)?;
        self.check_directory()?;
        Self::check_slot_file(&path)?;
        fs::remove_file(&path).map_err(|source| GameplayError::io(&path, source))
    }

    fn slot_path(&self, slot: &str) -> Result<PathBuf, GameplayError> {
        validate_slot(slot)?;
        // Keep allowed slot IDs like "con" and "nul" portable on Windows.
        Ok(self
            .root
            .join(format!("{SLOT_PREFIX}{slot}{SLOT_EXTENSION}")))
    }

    fn check_directory(&self) -> Result<bool, GameplayError> {
        match fs::symlink_metadata(&self.root) {
            Ok(metadata) if metadata.is_dir() && !is_link(&metadata) => Ok(true),
            Ok(_) => Err(GameplayError::InvalidSaveDirectory(self.root.clone())),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(source) => Err(GameplayError::io(&self.root, source)),
        }
    }

    fn check_slot_file(path: &Path) -> Result<(), GameplayError> {
        match fs::symlink_metadata(path) {
            Ok(metadata) if metadata.is_file() && !is_link(&metadata) => Ok(()),
            Ok(_) => Err(GameplayError::InvalidSlotFile(path.to_owned())),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(source) => Err(GameplayError::io(path, source)),
        }
    }

    fn read_file(&self, path: &Path) -> Result<(SlotFile<GameSnapshot>, u64), GameplayError> {
        let contents = Self::read_contents(path)?;
        Ok((self.decode(path, &contents)?, fingerprint(&contents)))
    }

    fn read_contents(path: &Path) -> Result<Vec<u8>, GameplayError> {
        Self::check_slot_file(path)?;
        fs::read(path).map_err(|source| match source.kind() {
            io::ErrorKind::NotFound => GameplayError::MissingSlot(path.to_owned()),
            _ => GameplayError::io(path, source),
        })
    }

    fn decode(
        &self,
        path: &Path,
        contents: &[u8],
    ) -> Result<SlotFile<GameSnapshot>, GameplayError> {
        #[cfg(any(test, feature = "test-reads"))]
        DECODED_HERE.set(DECODED_HERE.get() + 1);
        let encoded = std::str::from_utf8(contents).map_err(|source| GameplayError::NotUtf8 {
            path: path.to_owned(),
            source,
        })?;
        let mut file: SlotFile<GameSnapshot> = match ron::from_str(encoded) {
            Ok(file) => file,
            Err(source) => {
                // A newer game may have written fields that are unknown here.
                // That file is not damaged.
                if let Ok(header) = ron::from_str::<SlotHeader>(encoded) {
                    if !(1..=SAVE_VERSION).contains(&header.version) {
                        return Err(GameplayError::UnsupportedVersion(header.version));
                    }
                    self.check_project(header.project_id)?;
                }
                return Err(GameplayError::Decode {
                    path: path.to_owned(),
                    source: Box::new(source),
                });
            }
        };
        match file.version {
            1 => {
                file.world.dialogue = crate::DialogueSave::default();
                file.world.journal = crate::Journal::default();
            }
            2..=SAVE_VERSION => {}
            other => return Err(GameplayError::UnsupportedVersion(other)),
        }
        if file.version < 4 {
            file.world.inventories = crate::new_game_inventories();
        } else {
            file.world
                .inventories
                .entry(crate::PLAYER_INVENTORY.to_owned())
                .or_default();
        }
        if file.version < 5 {
            file.world.equipment = crate::new_game_equipment();
        } else {
            file.world
                .equipment
                .entry(crate::PLAYER_EQUIPMENT.to_owned())
                .or_default();
        }
        if file.version < 3 {
            file.world.clock = None;
            for snapshot in file.world.scenes.values_mut() {
                snapshot.residents.clear();
            }
        }
        file.project_id = self.check_project(file.project_id)?;
        file.world
            .validate()
            .map_err(|source| GameplayError::InvalidSlotContents {
                path: path.to_owned(),
                source: Box::new(source),
            })?;
        Ok(file)
    }

    fn check_project(&self, actual: String) -> Result<String, GameplayError> {
        if actual != self.project_id {
            return Err(GameplayError::WrongProject {
                expected: self.project_id.clone(),
                actual,
            });
        }
        Ok(actual)
    }
}

impl SlotFile<GameSnapshot> {
    fn info(self, slot: &str) -> SaveInfo {
        SaveInfo {
            slot: slot.to_owned(),
            label: self.label,
            saved_at: self.saved_at,
            scene: self.world.active_scene,
        }
    }
}

/// The existing slot survives a failed replacement.
fn put_in_place(
    temporary: NamedTempFile,
    path: &Path,
    backup: Option<&Path>,
) -> Result<(), GameplayError> {
    // PersistError owns the temporary file and removes it on drop.
    let Err(error) = temporary.persist(path) else {
        return Ok(());
    };
    // The original is still in place. Repeated attempts must not fill the disk
    // with copies of it.
    if let Some(backup) = backup
        && let Err(error) = fs::remove_file(backup)
    {
        tracing::warn!(path = %backup.display(), %error, "Could not remove an unneeded copy");
    }
    Err(GameplayError::write(path, error.error))
}

fn slot_name(file_name: &str) -> Option<&str> {
    file_name
        .strip_prefix(SLOT_PREFIX)?
        .strip_suffix(SLOT_EXTENSION)
}

/// A slot ID is the stable tie-breaker for saves made in the same millisecond.
pub(crate) fn newest_first(saves: &mut [SaveInfo]) {
    saves.sort_unstable_by(|left, right| {
        right
            .saved_at
            .cmp(&left.saved_at)
            .then_with(|| left.slot.cmp(&right.slot))
    });
}

fn fingerprint(contents: &[u8]) -> u64 {
    let mut hasher = DefaultHasher::new();
    hasher.write(contents);
    hasher.finish()
}

fn is_link(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // Junctions also redirect an ordinary path lookup. Reject reparse
        // points at the saves directory and slot files, not just symlinks.
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::{
        collections::BTreeMap,
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        },
    };

    use limb_scene::{SceneFile, SerializedEntity, Uuid};
    use tracing::{Event, Level, Subscriber};
    use tracing_subscriber::{Layer, layer::Context, prelude::*};

    use super::*;
    use crate::{BodyVelocity, Fact, Facts, SaveProblem, SceneSnapshot, ScriptState, StateValue};

    const SCENE_STREET: &str = "scenes/village.ron";
    const SCENE_HOUSE: &str = "scenes/house.ron";

    pub(crate) fn fixture() -> anyhow::Result<GameSnapshot> {
        let entity = Uuid::new_v4();
        let mut facts = Facts::default();
        facts.set("house.item_taken", Fact::Bool(true))?;
        let snapshot = SceneSnapshot {
            scene: SceneFile {
                version: 1,
                entities: vec![SerializedEntity {
                    uuid: entity,
                    parent: None,
                    components: BTreeMap::from([
                        ("Tag".to_string(), ron::from_str(r#""Яблоко""#)?),
                        (
                            "CameraComponent".to_string(),
                            ron::from_str(
                                r#"{"vertical_fov":0.75,"near":0.05,"far":30.0,"ev100":9.7}"#,
                            )?,
                        ),
                    ]),
                }],
            },
            scripts: BTreeMap::from([(
                entity,
                ScriptState {
                    started: true,
                    state: StateValue::Table(vec![(
                        StateValue::String("test_entity".into()),
                        StateValue::Entity(entity),
                    )]),
                },
            )]),
            velocities: BTreeMap::from([(
                entity,
                BodyVelocity {
                    linear: [2.25, 0.25, 10.5],
                    angular: [-4.25, 0.0, 2.0],
                },
            )]),
            characters: BTreeMap::new(),
            residents: BTreeMap::new(),
            camera: Some(entity),
            accumulator_seconds: 0.003_123_456_789_01,
            water_seconds: 360_000.123_456_789,
        };
        Ok(GameSnapshot {
            music: None,
            dialogue: Default::default(),
            journal: Default::default(),
            clock: None,
            active_scene: SCENE_HOUSE.into(),
            scenes: BTreeMap::from([
                (SCENE_STREET.to_string(), snapshot.clone()),
                (SCENE_HOUSE.to_string(), snapshot),
            ]),
            facts,
            inventories: crate::new_game_inventories(),
            equipment: crate::new_game_equipment(),
            game_state: StateValue::Table(vec![(
                StateValue::String("inventory".into()),
                StateValue::Table(vec![
                    (StateValue::Number(1.0), StateValue::String("яблоко".into())),
                    (StateValue::Bool(true), StateValue::Bool(false)),
                ]),
            )]),
        })
    }

    #[test]
    fn slot_round_trip_preserves_world_and_atomically_replaces_it() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("saves");
        let store = SlotStore::new(root.clone(), "game".into());
        assert!(store.list()?.is_empty());
        let mut snapshot = fixture()?;
        store.save("con", Some("Деревня, день 3"), &snapshot)?;
        let original = fs::read(store.slot_path("con")?)?;
        assert_eq!(store.load("con")?, snapshot);
        assert_eq!(store.list()?[0].label.as_deref(), Some("Деревня, день 3"));

        snapshot.active_scene = SCENE_STREET.into();
        store.save("con", None, &snapshot)?;
        assert_eq!(store.load("con")?, snapshot);
        assert_eq!(store.list()?[0].label, None);
        assert_ne!(fs::read(store.slot_path("con")?)?, original);
        assert_eq!(fs::read_dir(root)?.count(), 1, "no temporary files remain");
        store.delete("con")?;
        assert!(store.list()?.is_empty());
        Ok(())
    }

    #[test]
    fn v1_slots_migrate_with_empty_dialogue_and_journal() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let store = SlotStore::new(temp.path().to_owned(), "test".into());
        let snapshot = fixture()?;
        store.save("old", None, &snapshot)?;
        let path = store.slot_path("old")?;
        let text = fs::read_to_string(&path)?;
        assert!(text.contains("version: 5,"));
        assert!(!text.contains("dialogue:"));
        assert!(!text.contains("journal:"));
        fs::write(&path, text.replacen("version: 5,", "version: 1,", 1))?;
        let migrated = store.load("old")?;
        assert!(migrated.dialogue.is_empty());
        assert_eq!(migrated.journal, crate::Journal::default());
        assert_eq!(migrated, snapshot);
        Ok(())
    }

    #[test]
    fn v3_stores_clock_and_resident_intent_and_v2_migrates() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let store = SlotStore::new(temp.path().to_owned(), "test".into());
        let mut snapshot = fixture()?;
        snapshot.clock = Some(crate::ClockSnapshot {
            day: 4,
            seconds: 100.25,
            scale: 72.0,
        });
        let house = snapshot
            .scenes
            .get_mut(SCENE_HOUSE)
            .expect("fixture has a house");
        let resident = house
            .scene
            .entities
            .first()
            .expect("fixture has an entity")
            .uuid;
        house.residents.insert(
            resident,
            crate::ResidentSave {
                point: Some("fountain".into()),
                scheduled: false,
                entry: None,
                arrived: false,
            },
        );
        store.save("v3", None, &snapshot)?;
        assert_eq!(store.load("v3")?, snapshot);
        let path = store.slot_path("v3")?;
        let text = fs::read_to_string(&path)?;
        fs::write(&path, text.replacen("version: 5,", "version: 2,", 1))?;
        let migrated = store.load("v3")?;
        assert!(migrated.clock.is_none());
        assert!(migrated.scenes[SCENE_HOUSE].residents.is_empty());
        assert_eq!(migrated.facts, snapshot.facts);
        assert_eq!(migrated.game_state, snapshot.game_state);
        Ok(())
    }

    #[test]
    fn v4_round_trips_named_inventories_and_v3_defaults_to_empty_player() -> anyhow::Result<()> {
        use crate::PLAYER_INVENTORY;

        let temp = tempfile::tempdir()?;
        let store = SlotStore::new(temp.path().to_owned(), "test".into());
        let mut snapshot = fixture()?;
        snapshot.clock = Some(crate::ClockSnapshot {
            day: 2,
            seconds: 300.,
            scale: 0.,
        });
        snapshot
            .inventories
            .get_mut(PLAYER_INVENTORY)
            .expect("the fixture has the player inventory")
            .add(
                "counterweight",
                1,
                Some(StateValue::Table(vec![(
                    StateValue::String("condition".into()),
                    StateValue::Number(0.75),
                )])),
                1,
            )?;
        snapshot
            .inventories
            .entry("overflow".into())
            .or_default()
            .add("ribbon", 7, None, 5)?;
        store.save("v4", None, &snapshot)?;
        assert_eq!(store.load("v4")?, snapshot);

        let path = store.slot_path("v3")?;
        snapshot.inventories.clear();
        store.save("v3", None, &snapshot)?;
        let text = fs::read_to_string(&path)?;
        assert!(!text.contains("inventories:"));
        fs::write(&path, text.replacen("version: 5,", "version: 3,", 1))?;
        let migrated = store.load("v3")?;
        assert_eq!(migrated.inventories, crate::new_game_inventories());
        assert_eq!(migrated.clock, snapshot.clock);
        Ok(())
    }

    #[test]
    fn v5_preserves_equipment_and_v4_preserves_inventory_without_equipment() -> anyhow::Result<()> {
        use crate::{PLAYER_EQUIPMENT, PLAYER_INVENTORY};

        let temp = tempfile::tempdir()?;
        let store = SlotStore::new(temp.path().to_owned(), "test".into());
        let mut snapshot = fixture()?;
        snapshot
            .inventories
            .entry(PLAYER_INVENTORY.into())
            .or_default()
            .add("ribbon", 2, None, 4)?;
        snapshot
            .equipment
            .entry(PLAYER_EQUIPMENT.into())
            .or_default()
            .insert(
                "head".into(),
                limb_scene::EquippedItem {
                    id: "straw_hat".into(),
                    state: Some(StateValue::Table(vec![(
                        StateValue::String("condition".into()),
                        StateValue::Number(0.75),
                    )])),
                },
            );
        store.save("v5", None, &snapshot)?;
        assert_eq!(store.load("v5")?, snapshot);

        snapshot.equipment.clear();
        store.save("v4", None, &snapshot)?;
        let path = store.slot_path("v4")?;
        let encoded = fs::read_to_string(&path)?;
        assert!(!encoded.contains("equipment:"));
        fs::write(&path, encoded.replacen("version: 5,", "version: 4,", 1))?;
        let migrated = store.load("v4")?;
        assert_eq!(migrated.equipment, crate::new_game_equipment());
        assert_eq!(migrated.inventories, snapshot.inventories);
        assert_eq!(migrated.scenes, snapshot.scenes);
        Ok(())
    }

    #[test]
    fn a_64_kib_journal_note_survives_the_slot_round_trip_byte_for_byte() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let store = SlotStore::new(temp.path().to_owned(), "test".into());
        let mut snapshot = fixture()?;
        let line = "Прочитать записку у мельницы.\n";
        let size = 64 * 1024;
        let mut notes = line.repeat(size / line.len());
        notes.push_str(&" ".repeat(size - notes.len()));
        assert_eq!(notes.len(), size);
        let catalog = crate::FactsCatalog::default();
        let id = snapshot.journal.add_note(&catalog, None, notes.clone())?;
        store.save("notes", None, &snapshot)?;
        let restored = store.load("notes")?.journal;
        assert_eq!(restored, snapshot.journal);
        assert!(restored.entries(None).any(|entry| {
            entry.id == id
                && matches!(&entry.content, crate::JournalContent::Note(text) if text == &notes)
        }));
        Ok(())
    }

    #[test]
    fn corrupt_incompatible_and_foreign_slots_do_not_hide_healthy_ones() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().to_path_buf();
        let store = SlotStore::new(root.clone(), "game".into());
        let snapshot = fixture()?;
        store.save("valid", None, &snapshot)?;
        let original = fs::read_to_string(store.slot_path("valid")?)?;
        fs::write(
            store.slot_path("version")?,
            original.replacen("version: 5,", "version: 6,", 1),
        )?;
        fs::write(store.slot_path("broken")?, b"invalid save")?;
        let foreign = SlotStore::new(root, "foreign".into());
        foreign.save("foreign", None, &snapshot)?;
        assert!(matches!(
            store.load("version"),
            Err(GameplayError::UnsupportedVersion(6))
        ));
        assert!(matches!(
            store.load("broken"),
            Err(GameplayError::Decode { .. })
        ));
        assert!(matches!(
            store.load("foreign"),
            Err(GameplayError::WrongProject { .. })
        ));
        let warnings = Arc::new(AtomicUsize::new(0));
        let subscriber = tracing_subscriber::registry().with(CountWarnings(Arc::clone(&warnings)));
        let listed = tracing::subscriber::with_default(subscriber, || store.list())?;
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].slot, "valid");
        assert_eq!(warnings.load(Ordering::Relaxed), 3);
        Ok(())
    }

    #[test]
    fn latest_save_first_and_ties_have_stable_order() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let store = SlotStore::new(temp.path().into(), "game".into());
        let snapshot = fixture()?;
        for (slot, saved_at) in [("z", 22), ("b", 8), ("a", 8)] {
            fs::write(
                store.slot_path(slot)?,
                ron::to_string(&SlotFile {
                    version: SAVE_VERSION,
                    project_id: "game".into(),
                    label: None,
                    saved_at,
                    world: &snapshot,
                })?,
            )?;
        }
        let saves = store.list()?;
        assert_eq!(
            saves
                .iter()
                .map(|save| (save.slot.as_str(), save.saved_at))
                .collect::<Vec<_>>(),
            [("z", 22), ("a", 8), ("b", 8)]
        );
        Ok(())
    }

    #[test]
    fn invalid_snapshot_leaves_existing_slot_untouched() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let store = SlotStore::new(temp.path().into(), "game".into());
        let mut snapshot = fixture()?;
        store.save("quick", None, &snapshot)?;
        let original = fs::read(store.slot_path("quick")?)?;
        snapshot.active_scene = "missing".into();
        assert!(matches!(
            store.save("quick", None, &snapshot),
            Err(GameplayError::MissingActiveScene(_))
        ));
        assert_eq!(fs::read(store.slot_path("quick")?)?, original);

        snapshot.active_scene = SCENE_HOUSE.into();
        let house = snapshot
            .scenes
            .get_mut(SCENE_HOUSE)
            .expect("fixture contains a house snapshot");
        house.accumulator_seconds = f64::NAN;
        assert!(matches!(
            store.save("quick", None, &snapshot),
            Err(GameplayError::InvalidAccumulator { .. })
        ));
        let house = snapshot
            .scenes
            .get_mut(SCENE_HOUSE)
            .expect("fixture contains a house snapshot");
        house.accumulator_seconds = 0.0;
        for seconds in [f64::INFINITY, -1.0] {
            let mut snapshot = snapshot.clone();
            let house = snapshot.scenes.get_mut(SCENE_HOUSE);
            house
                .expect("fixture contains a house snapshot")
                .water_seconds = seconds;
            assert!(matches!(
                store.save("quick", None, &snapshot),
                Err(GameplayError::InvalidWaterTime { .. })
            ));
        }
        let house = snapshot
            .scenes
            .get_mut(SCENE_HOUSE)
            .expect("fixture contains a house snapshot");
        house
            .velocities
            .values_mut()
            .next()
            .expect("fixture contains a body velocity")
            .angular[1] = f32::INFINITY;
        assert!(matches!(
            store.save("quick", None, &snapshot),
            Err(GameplayError::NonFiniteVelocity { .. })
        ));
        assert_eq!(fs::read(store.slot_path("quick")?)?, original);
        Ok(())
    }

    #[test]
    fn slot_validation_rejects_paths_and_invalid_ascii_but_accepts_64_bytes() {
        for invalid in [
            "",
            ".",
            "..",
            "../slot",
            "a/b",
            "a\\b",
            "a:b",
            "/slot",
            "c:/x",
            "a.ron",
            "UP",
            " ",
            "тест",
            &"x".repeat(65),
        ] {
            assert!(matches!(
                validate_slot(invalid),
                Err(GameplayError::InvalidSlot(_))
            ));
        }
        for valid in ["a", "_-0", "quick", "con", &"x".repeat(64)] {
            assert!(validate_slot(valid).is_ok());
        }
    }

    #[cfg(unix)]
    #[test]
    fn slot_and_save_directory_symlinks_are_not_followed() -> anyhow::Result<()> {
        use std::os::unix::fs::symlink;

        let temp = tempfile::tempdir()?;
        let root = temp.path().join("saves");
        fs::create_dir(&root)?;
        let store = SlotStore::new(root.clone(), "game".into());
        let outside = temp.path().join("author-scene.ron");
        fs::write(&outside, b"author file")?;
        symlink(&outside, store.slot_path("quick")?)?;
        let snapshot = fixture()?;
        assert!(matches!(
            store.load("quick"),
            Err(GameplayError::InvalidSlotFile(_))
        ));
        assert!(matches!(
            store.save("quick", None, &snapshot),
            Err(GameplayError::InvalidSlotFile(_))
        ));
        assert!(matches!(
            store.delete("quick"),
            Err(GameplayError::InvalidSlotFile(_))
        ));
        assert_eq!(fs::read(outside)?, b"author file");

        let alias = temp.path().join("alias");
        symlink(&root, &alias)?;
        let redirected = SlotStore::new(alias, "game".into());
        assert!(matches!(
            redirected.list(),
            Err(GameplayError::InvalidSaveDirectory(_))
        ));
        assert!(matches!(
            redirected.save("new", None, &snapshot),
            Err(GameplayError::InvalidSaveDirectory(_))
        ));
        assert!(!store.slot_path("new")?.exists());
        Ok(())
    }

    /// Files that `store` must not lose, with the reason to refuse them.
    pub(crate) fn unusable_files(
        store: &SlotStore,
    ) -> anyhow::Result<Vec<(&'static str, Vec<u8>, SaveProblem)>> {
        store.save("sample", Some("Гавань"), &fixture()?)?;
        let path = store.slot_path("sample")?;
        let good = fs::read_to_string(&path)?;
        fs::remove_file(&path)?;
        let version = |number: u32| {
            let changed = good.replacen("version: 5,", &format!("version: {number},"), 1);
            assert_ne!(changed, good);
            changed
        };
        let foreign = good.replacen(
            &format!("project_id: {:?}", store.project_id),
            "project_id: \"another\"",
            1,
        );
        assert_ne!(foreign, good);
        // A later format may differ in more than its number.
        let later = version(7).replacen("world: (", "weather: Rain(3), world: (tide: 4,", 1);
        let mut invalid_text = good.clone().into_bytes();
        let label = good.find("Гавань").expect("the label is in the file");
        invalid_text[label] = 0xff;
        let half = good.as_bytes()[..good.len() * 3 / 5].to_vec();
        Ok(vec![
            ("half", half, SaveProblem::Damaged),
            ("text", invalid_text, SaveProblem::Damaged),
            ("empty", Vec::new(), SaveProblem::Damaged),
            ("newer", version(6).into(), SaveProblem::UnsupportedVersion),
            ("later", later.into(), SaveProblem::UnsupportedVersion),
            ("foreign", foreign.into(), SaveProblem::Foreign),
        ])
    }

    fn backups(store: &SlotStore, slot: &str) -> anyhow::Result<Vec<Vec<u8>>> {
        let mut files = Vec::new();
        for entry in fs::read_dir(store.root())? {
            let path = entry?.path();
            let name = path.file_name().and_then(|name| name.to_str());
            if name.is_some_and(|name| name.starts_with(&format!("backup-{slot}-"))) {
                files.push(fs::read(path)?);
            }
        }
        Ok(files)
    }

    #[test]
    fn a_save_keeps_a_copy_of_every_file_that_it_cannot_read() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let store = SlotStore::new(temp.path().into(), "game".into());
        let snapshot = fixture()?;
        for (slot, original, problem) in unusable_files(&store)? {
            let path = store.slot_path(slot)?;
            fs::write(&path, &original)?;
            let error = store.load(slot).expect_err("the file is unusable");
            assert_eq!(error.problem(), problem, "{slot}: {error}");
            assert_eq!(fs::read(&path)?, original, "loading changes nothing");

            let saved = store.replace(slot, None, &snapshot, None)?;
            assert!(saved.backup.is_some());
            assert_eq!(store.load(slot)?, snapshot);
            assert_eq!(backups(&store, slot)?, std::slice::from_ref(&original));

            // The new file is sound, so the next save makes no copy.
            assert!(store.replace(slot, None, &snapshot, None)?.backup.is_none());
            // Another accident with the same slot leaves the first copy alone.
            fs::write(&path, b"another accident")?;
            store.save(slot, None, &snapshot)?;
            let copies = backups(&store, slot)?;
            assert_eq!(copies.len(), 2);
            assert!(copies.contains(&original));
            assert!(copies.contains(&b"another accident".to_vec()));
        }
        // Copies are not offered as slots.
        assert_eq!(store.list()?.len(), 6);
        Ok(())
    }

    #[test]
    fn copies_of_the_same_moment_do_not_replace_each_other() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let store = SlotStore::new(temp.path().into(), "game".into());
        let path = store.slot_path("quick")?;
        for contents in ["first", "second", "third"] {
            fs::write(&path, contents)?;
            assert!(store.protect("quick", &path, 1234, None)?.is_some());
        }
        let mut copies = backups(&store, "quick")?;
        copies.sort();
        assert_eq!(copies, [&b"first"[..], b"second", b"third"]);
        Ok(())
    }

    #[test]
    fn the_file_itself_decides_and_not_what_was_known_about_it() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let store = SlotStore::new(temp.path().into(), "game".into());
        let snapshot = fixture()?;
        let known = store.replace("quick", None, &snapshot, None)?.slot.contents;
        let decoded = slots_decoded_on_this_thread();
        let saved = store.replace("quick", None, &snapshot, Some(known))?;
        assert!(saved.backup.is_none());
        assert_eq!(slots_decoded_on_this_thread(), decoded);

        fs::write(store.slot_path("quick")?, b"replaced by somebody")?;
        let saved = store.replace("quick", None, &snapshot, Some(saved.slot.contents))?;
        assert!(saved.backup.is_some());
        assert_eq!(backups(&store, "quick")?, [b"replaced by somebody"]);
        Ok(())
    }

    #[test]
    fn a_failed_replacement_keeps_the_original_and_no_copies() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let store = SlotStore::new(temp.path().into(), "game".into());
        // A file cannot take the place of a directory with something in it.
        let path = store.slot_path("quick")?;
        fs::create_dir(&path)?;
        fs::write(path.join("inside"), b"original")?;
        let backup = temp.path().join("backup-quick-1.ron");
        fs::write(&backup, b"copy")?;
        let error = put_in_place(store.temporary(b"new")?, &path, Some(&backup))
            .expect_err("the replacement cannot succeed");
        assert_eq!(error.problem(), SaveProblem::WriteFailed);
        assert_eq!(fs::read(path.join("inside"))?, b"original");
        assert_eq!(fs::read_dir(temp.path())?.count(), 1);

        // Saving refuses such a slot before it writes anything.
        let error = store
            .save("quick", None, &fixture()?)
            .expect_err("a directory is not a slot");
        assert_eq!(error.problem(), SaveProblem::Unreadable);
        assert_eq!(fs::read_dir(temp.path())?.count(), 1);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn without_a_copy_or_a_look_at_the_file_nothing_is_replaced() -> anyhow::Result<()> {
        use std::os::unix::fs::PermissionsExt;

        let temp = tempfile::tempdir()?;
        let root = temp.path().join("saves");
        fs::create_dir(&root)?;
        let store = SlotStore::new(root.clone(), "game".into());
        let path = store.slot_path("quick")?;
        fs::write(&path, b"damaged")?;

        fs::set_permissions(&path, fs::Permissions::from_mode(0o000))?;
        if fs::read(&path).is_ok() {
            // The administrator reads everything, and there is nothing to test.
            return Ok(());
        }
        let error = store
            .save("quick", None, &fixture()?)
            .expect_err("nobody knows what the file holds");
        assert_eq!(error.problem(), SaveProblem::Unreadable);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;

        fs::set_permissions(&root, fs::Permissions::from_mode(0o500))?;
        let refused = store.protect("quick", &path, 1, None);
        let saved = store.save("quick", None, &fixture()?);
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700))?;
        let error = refused.expect_err("a copy cannot be made");
        assert_eq!(error.problem(), SaveProblem::BackupFailed);
        let error = saved.expect_err("nothing can be written");
        assert_eq!(error.problem(), SaveProblem::WriteFailed);
        assert_eq!(fs::read(&path)?, b"damaged");
        assert_eq!(fs::read_dir(&root)?.count(), 1);
        Ok(())
    }

    struct CountWarnings(Arc<AtomicUsize>);

    impl<S: Subscriber> Layer<S> for CountWarnings {
        fn on_event(&self, event: &Event<'_>, _: Context<'_, S>) {
            if event.metadata().level() == &Level::WARN {
                self.0.fetch_add(1, Ordering::Relaxed);
            }
        }
    }
}
