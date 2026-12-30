use std::{io, path::PathBuf, time::SystemTimeError};

use limb_scene::Uuid;

#[derive(Debug, thiserror::Error)]
pub enum GameplayError {
    #[error("invalid game inventory name {0:?}")]
    InvalidInventoryName(String),
    #[error("invalid game inventory {name:?}: {source}")]
    InvalidInventory {
        name: String,
        #[source]
        source: limb_scene::InventoryError,
    },
    #[error("invalid game equipment name {0:?}")]
    InvalidEquipmentName(String),
    #[error("invalid game equipment {name:?}: {source}")]
    InvalidEquipment {
        name: String,
        #[source]
        source: limb_scene::EquipmentError,
    },
    #[error("invalid saved clock: {0}")]
    InvalidClock(String),
    #[error(transparent)]
    Journal(#[from] crate::JournalError),
    #[error("fact key must contain 1–128 UTF-8 bytes and no control characters: {0:?}")]
    InvalidFactKey(String),
    #[error("fact {0:?} must contain a finite number")]
    NonFiniteFact(String),
    #[error("fact {0:?} is not numeric")]
    NotNumeric(String),
    #[error(
        "slot name must contain 1–64 ASCII lowercase letters, digits, underscores or hyphens: {0:?}"
    )]
    InvalidSlot(String),
    #[error("save slot path is not a regular file: {0}")]
    InvalidSlotFile(PathBuf),
    #[error("save directory is not a regular directory: {0}")]
    InvalidSaveDirectory(PathBuf),
    #[error("unsupported save version {0}")]
    UnsupportedVersion(u32),
    #[error("save belongs to project {actual:?}, not {expected:?}")]
    WrongProject { expected: String, actual: String },
    #[error("invalid dialogue snapshot for speaker {speaker}: {problem}")]
    InvalidDialogueSnapshot {
        speaker: Uuid,
        problem: &'static str,
    },
    #[error("save has no snapshot for its active scene {0:?}")]
    MissingActiveScene(String),
    #[error("unsupported scene snapshot version in {scene:?}")]
    SceneVersion {
        scene: String,
        #[source]
        source: Box<limb_scene::SceneError>,
    },
    #[error("invalid fixed-step accumulator {seconds} s in scene {scene:?}")]
    InvalidAccumulator { scene: String, seconds: f64 },
    #[error("invalid water_seconds {seconds} in scene {scene:?}")]
    InvalidWaterTime { scene: String, seconds: f64 },
    #[error("non-finite body velocity in scene {scene:?} for entity {entity}")]
    NonFiniteVelocity { scene: String, entity: Uuid },
    #[error("save slot does not exist: {0}")]
    MissingSlot(PathBuf),
    #[error("save slot {path} is not UTF-8 text")]
    NotUtf8 {
        path: PathBuf,
        #[source]
        source: std::str::Utf8Error,
    },
    #[error("save slot {path} holds an invalid game")]
    InvalidSlotContents {
        path: PathBuf,
        #[source]
        source: Box<GameplayError>,
    },
    #[error("could not decode save slot {path}")]
    Decode {
        path: PathBuf,
        #[source]
        source: Box<ron::error::SpannedError>,
    },
    #[error("could not encode save slot {path}")]
    Encode {
        path: PathBuf,
        #[source]
        source: ron::Error,
    },
    #[error("save slot I/O at {path}")]
    SaveIo {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("could not write save slot {path}")]
    SaveWrite {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("could not keep a copy of the unreadable save slot {path}, so it was not replaced")]
    SaveBackup {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("the system clock is before the Unix epoch")]
    Clock(#[from] SystemTimeError),
}

/// Why a slot cannot be used, or why saving or loading has failed. Scripts
/// get the code; the paths and details stay in the log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum SaveProblem {
    Missing,
    Damaged,
    UnsupportedVersion,
    Foreign,
    /// No access, or something else than a regular file has the slot's name.
    Unreadable,
    /// The file is sound, but this version of the game cannot continue from it.
    Incompatible,
    SnapshotFailed,
    WriteFailed,
    BackupFailed,
    /// The scene changed before the request had its turn.
    Cancelled,
}

impl SaveProblem {
    pub fn code(self) -> &'static str {
        match self {
            Self::Missing => "missing",
            Self::Damaged => "damaged",
            Self::UnsupportedVersion => "unsupported_version",
            Self::Foreign => "foreign",
            Self::Unreadable => "unreadable",
            Self::Incompatible => "incompatible",
            Self::SnapshotFailed => "snapshot_failed",
            Self::WriteFailed => "write_failed",
            Self::BackupFailed => "backup_failed",
            Self::Cancelled => "cancelled",
        }
    }
}

impl GameplayError {
    pub fn problem(&self) -> SaveProblem {
        match self {
            Self::MissingSlot(_) => SaveProblem::Missing,
            Self::NotUtf8 { .. } | Self::Decode { .. } | Self::InvalidSlotContents { .. } => {
                SaveProblem::Damaged
            }
            Self::UnsupportedVersion(_) => SaveProblem::UnsupportedVersion,
            Self::WrongProject { .. } => SaveProblem::Foreign,
            Self::InvalidSlotFile(_) | Self::InvalidSaveDirectory(_) | Self::SaveIo { .. } => {
                SaveProblem::Unreadable
            }
            Self::SaveWrite { .. } => SaveProblem::WriteFailed,
            Self::SaveBackup { .. } => SaveProblem::BackupFailed,
            // Everything else is about the running game and not about a file.
            _ => SaveProblem::SnapshotFailed,
        }
    }

    pub(crate) fn write(path: &std::path::Path, source: io::Error) -> Self {
        Self::SaveWrite {
            path: path.to_owned(),
            source,
        }
    }

    pub(crate) fn io(path: &std::path::Path, source: io::Error) -> Self {
        Self::SaveIo {
            path: path.to_owned(),
            source,
        }
    }
}
