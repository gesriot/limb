//! What the save slots hold, kept in memory. Scripts ask for it inside a hook
//! with a time budget, so files are read and parsed on a thread of their own.

use std::{
    collections::BTreeMap,
    sync::mpsc::{Receiver, Sender, TryRecvError, channel},
    thread,
    time::{Duration, Instant},
};

use crate::{
    GameSnapshot, GameplayError, SaveInfo, SaveProblem, SlotStore,
    slots::{FileStamp, SavedSlot, newest_first},
};

type Checked = Result<SavedSlot, SaveProblem>;

const RESCAN: Duration = Duration::from_millis(500);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlotStatus {
    /// There is certainly no file, so nothing can be lost by saving.
    Missing,
    Checking,
    Ready,
    Problem(SaveProblem),
}

impl SlotStatus {
    pub fn code(self) -> &'static str {
        match self {
            Self::Missing => "missing",
            Self::Checking => "checking",
            Self::Ready => "ready",
            Self::Problem(problem) => problem.code(),
        }
    }
}

enum State {
    Checking,
    Checked(Checked),
}

struct Entry {
    stamp: Option<FileStamp>,
    state: State,
}

enum Update {
    /// The slots that exist, and whether each has to be read again.
    Listing(Vec<(String, bool)>),
    Checked(String, Option<FileStamp>, Checked),
    Directory(GameplayError),
}

/// The project's slots together with the result of their last check.
pub struct SlotIndex {
    store: SlotStore,
    entries: BTreeMap<String, Entry>,
    /// The directory itself could not be read, so no slot is known.
    directory: Option<SaveProblem>,
    listed: bool,
    /// Slots that the game changed after the running scan had started. What
    /// that scan says about them may be older than the change.
    changed: Vec<String>,
    scan: Option<Receiver<Update>>,
    finished: Option<Instant>,
    wanted: bool,
}

impl SlotIndex {
    /// Start reading the slots; `wait` completes this first check.
    pub fn new(store: SlotStore) -> Self {
        let mut index = Self {
            store,
            entries: BTreeMap::new(),
            directory: None,
            listed: false,
            changed: Vec::new(),
            scan: None,
            finished: None,
            wanted: false,
        };
        index.start_scan();
        index
    }

    /// Finish the scan in progress. For the start of a game, never for a frame.
    pub fn wait(&mut self) {
        if let Some(scan) = self.scan.take() {
            for update in &scan {
                self.apply(update);
            }
            self.finish_scan();
        }
    }

    /// Take in what the running scan has found and look at the files again if
    /// somebody has asked about them. Does not read files itself.
    pub fn poll(&mut self) {
        while let Some(scan) = &self.scan {
            match scan.try_recv() {
                Ok(update) => self.apply(update),
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => self.finish_scan(),
            }
        }
        if self.wanted && self.finished.is_none_or(|at| at.elapsed() >= RESCAN) {
            self.start_scan();
        }
    }

    /// Ask for another look at the files after the current hook.
    pub fn request_check(&mut self) {
        self.wanted = true;
    }

    pub fn status(&self, slot: &str) -> Result<SlotStatus, GameplayError> {
        crate::validate_slot(slot)?;
        Ok(match self.entries.get(slot) {
            Some(entry) => match &entry.state {
                State::Checking => SlotStatus::Checking,
                State::Checked(Ok(_)) => SlotStatus::Ready,
                State::Checked(Err(problem)) => SlotStatus::Problem(*problem),
            },
            None => match self.directory {
                Some(problem) => SlotStatus::Problem(problem),
                None if self.listed => SlotStatus::Missing,
                None => SlotStatus::Checking,
            },
        })
    }

    /// The slots that can be loaded, newest first.
    pub fn ready(&self) -> Vec<SaveInfo> {
        let mut ready: Vec<_> = self
            .entries
            .values()
            .filter_map(|entry| match &entry.state {
                State::Checked(Ok(slot)) => Some(slot.info.clone()),
                _ => None,
            })
            .collect();
        newest_first(&mut ready);
        ready
    }

    /// Save, and report whether an unreadable file was copied aside first.
    pub fn save(
        &mut self,
        slot: &str,
        label: Option<&str>,
        snapshot: &GameSnapshot,
    ) -> Result<bool, GameplayError> {
        let known = self.entries.get(slot).and_then(|entry| match &entry.state {
            State::Checked(Ok(slot)) => Some(slot.contents),
            _ => None,
        });
        let saved = self.store.replace(slot, label, snapshot, known);
        self.mark_changed(slot);
        let saved = match saved {
            Ok(saved) => saved,
            Err(error) => {
                self.forget_stamp(slot);
                return Err(error);
            }
        };
        self.directory = None;
        self.entries.insert(
            slot.to_owned(),
            Entry {
                stamp: self.store.stamp(slot),
                state: State::Checked(Ok(saved.slot)),
            },
        );
        Ok(saved.backup.is_some())
    }

    /// Read the file itself and not what is known about it.
    pub fn load(&mut self, slot: &str) -> Result<GameSnapshot, GameplayError> {
        let loaded = self.store.load(slot);
        if loaded.is_err() {
            self.forget_stamp(slot);
        }
        loaded
    }

    pub fn delete(&mut self, slot: &str) -> Result<(), GameplayError> {
        self.store.delete(slot)?;
        self.mark_changed(slot);
        self.entries.remove(slot);
        Ok(())
    }

    fn mark_changed(&mut self, slot: &str) {
        if self.scan.is_some() && !self.changed.iter().any(|changed| changed == slot) {
            self.changed.push(slot.to_owned());
        }
    }

    /// The file is not what the index says. Read it again even if its size and
    /// time are the same.
    fn forget_stamp(&mut self, slot: &str) {
        if let Some(entry) = self.entries.get_mut(slot) {
            entry.stamp = None;
        }
        self.finished = None;
        self.wanted = true;
    }

    fn start_scan(&mut self) {
        self.wanted = false;
        let (sender, receiver) = channel();
        let store = self.store.clone();
        let known = self
            .entries
            .iter()
            .filter_map(|(slot, entry)| Some((slot.clone(), entry.stamp?)))
            .collect();
        match thread::Builder::new()
            .name("limb-save-slots".into())
            .spawn(move || scan(&store, &known, &sender))
        {
            Ok(_) => self.scan = Some(receiver),
            Err(error) => {
                // Nothing is known then, and the next question tries again.
                tracing::error!(%error, "Could not start checking the save slots");
                self.finished = Some(Instant::now());
            }
        }
    }

    fn finish_scan(&mut self) {
        self.scan = None;
        self.finished = Some(Instant::now());
        // A slot that changed during the scan has the result of that change.
        self.changed.clear();
        // The thread did not get to these files. They exist, so they must not
        // look like empty slots; without a stamp the next scan reads them.
        for entry in self.entries.values_mut() {
            if matches!(entry.state, State::Checking) {
                entry.state = State::Checked(Err(SaveProblem::Unreadable));
            }
        }
    }

    fn apply(&mut self, update: Update) {
        match update {
            // The game has used the directory since then.
            Update::Directory(_) if !self.changed.is_empty() => {}
            Update::Directory(error) => {
                let problem = error.problem();
                // The answer is the same at every look until somebody helps.
                if self.directory != Some(problem) {
                    tracing::warn!(%error, detail = ?error, "Could not list the save slots");
                }
                self.listed = false;
                self.directory = Some(problem);
                self.entries.clear();
            }
            Update::Listing(found) => {
                self.listed = true;
                self.directory = None;
                let changed = &self.changed;
                self.entries.retain(|slot, _| {
                    changed.contains(slot) || found.iter().any(|(name, _)| name == slot)
                });
                for (slot, unread) in found {
                    if unread && !self.changed.contains(&slot) {
                        self.entries.insert(
                            slot,
                            Entry {
                                stamp: None,
                                state: State::Checking,
                            },
                        );
                    }
                }
            }
            Update::Checked(slot, _, _) if self.changed.contains(&slot) => {}
            // Somebody removed the file after it had been listed.
            Update::Checked(slot, _, Err(SaveProblem::Missing)) => {
                self.entries.remove(&slot);
            }
            Update::Checked(slot, stamp, checked) => {
                let state = State::Checked(checked);
                self.entries.insert(slot, Entry { stamp, state });
            }
        }
    }
}

/// A closed channel means that the game no longer needs the answer.
fn scan(store: &SlotStore, known: &BTreeMap<String, FileStamp>, updates: &Sender<Update>) {
    let found = match store.slots() {
        Ok(found) => found,
        Err(error) => {
            // The receiver may be gone, and then nobody needs the answer.
            let _ = updates.send(Update::Directory(error));
            return;
        }
    };
    let found: Vec<_> = found
        .into_iter()
        .map(|slot| {
            let stamp = store.stamp(&slot);
            let unread = stamp.is_none() || known.get(&slot) != stamp.as_ref();
            (slot, stamp, unread)
        })
        .collect();
    let listing = found
        .iter()
        .map(|(slot, _, unread)| (slot.clone(), *unread))
        .collect();
    if updates.send(Update::Listing(listing)).is_err() {
        return;
    }
    for (slot, stamp, _) in found.into_iter().filter(|(_, _, unread)| *unread) {
        // The time is taken before reading. A file replaced in between looks
        // changed at the next scan and is read again.
        let checked = store.check(&slot).map_err(|error| {
            tracing::warn!(%slot, %error, detail = ?error, "Save slot cannot be loaded");
            error.problem()
        });
        if updates.send(Update::Checked(slot, stamp, checked)).is_err() {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::slots::{
        slots_decoded_on_this_thread,
        tests::{fixture, unusable_files},
    };

    fn opened(store: &SlotStore) -> SlotIndex {
        let mut index = SlotIndex::new(store.clone());
        index.wait();
        index
    }

    /// Look at the files now, without the pause between two looks.
    fn look(index: &mut SlotIndex) {
        index.finished = None;
        index.request_check();
        index.poll();
        index.wait();
    }

    fn code(index: &SlotIndex, slot: &str) -> anyhow::Result<&'static str> {
        Ok(index.status(slot)?.code())
    }

    #[test]
    fn every_kind_of_file_has_its_status_and_only_absence_is_missing() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let store = SlotStore::new(temp.path().into(), "game".into());
        let files = unusable_files(&store)?;
        for (slot, contents, _) in &files {
            fs::write(temp.path().join(format!("slot-{slot}.ron")), contents)?;
        }
        fs::create_dir(temp.path().join("slot-directory.ron"))?;
        store.save("good", None, &fixture()?)?;

        let decoded = slots_decoded_on_this_thread();
        let mut index = opened(&store);
        for (slot, _, problem) in &files {
            assert_eq!(code(&index, slot)?, problem.code(), "{slot}");
        }
        assert_eq!(code(&index, "directory")?, "unreadable");
        assert_eq!(code(&index, "good")?, "ready");
        assert_eq!(code(&index, "nothing")?, "missing");
        assert!(index.status("../outside").is_err());
        let ready = index.ready();
        assert_eq!(ready.len(), 1);
        assert_eq!(ready[0].slot, "good");
        for _ in 0..100 {
            index.request_check();
            index.poll();
        }
        index.wait();
        assert_eq!(
            slots_decoded_on_this_thread(),
            decoded,
            "only the other thread decodes slots"
        );
        Ok(())
    }

    #[test]
    fn a_status_is_checking_until_the_files_have_been_read() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let store = SlotStore::new(temp.path().into(), "game".into());
        store.save("quick", None, &fixture()?)?;
        let mut index = SlotIndex::new(store);
        // Nothing is taken from the thread before the next poll.
        assert_eq!(code(&index, "quick")?, "checking");
        assert_eq!(code(&index, "nothing")?, "checking");
        index.wait();
        assert_eq!(code(&index, "quick")?, "ready");
        assert_eq!(code(&index, "nothing")?, "missing");
        Ok(())
    }

    #[test]
    fn a_change_by_the_game_wins_over_an_earlier_look_at_the_file() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let store = SlotStore::new(temp.path().into(), "game".into());
        let snapshot = fixture()?;
        for slot in ["saved", "deleted"] {
            store.save(slot, Some("before"), &snapshot)?;
        }
        let mut index = opened(&store);

        // Both files are read before the game changes them, and the answers
        // are taken only after that.
        let (updates, scan) = channel();
        super::scan(&store, &BTreeMap::new(), &updates);
        drop(updates);
        index.scan = Some(scan);
        assert!(!index.save("saved", Some("after"), &snapshot)?);
        assert!(!index.save("created", None, &snapshot)?);
        index.delete("deleted")?;
        index.wait();
        assert_eq!(code(&index, "deleted")?, "missing");
        assert_eq!(code(&index, "created")?, "ready");
        let ready = index.ready();
        assert_eq!(ready.len(), 2);
        assert!(
            ready
                .iter()
                .any(|save| save.slot == "saved" && save.label.as_deref() == Some("after"))
        );
        Ok(())
    }

    #[test]
    fn files_changed_by_somebody_else_are_read_again() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let store = SlotStore::new(temp.path().into(), "game".into());
        let snapshot = fixture()?;
        let mut index = opened(&store);
        assert_eq!(code(&index, "quick")?, "missing");
        store.save("quick", None, &snapshot)?;
        store.save("other", None, &snapshot)?;
        look(&mut index);
        assert_eq!(code(&index, "quick")?, "ready");

        let path = temp.path().join("slot-quick.ron");
        let good = fs::read(&path)?;
        fs::write(&path, &good[..good.len() / 2])?;
        fs::remove_file(temp.path().join("slot-other.ron"))?;
        look(&mut index);
        assert_eq!(code(&index, "quick")?, "damaged");
        assert_eq!(code(&index, "other")?, "missing");
        assert!(index.ready().is_empty());
        assert!(index.save("quick", None, &snapshot)?, "a copy was made");
        assert_eq!(code(&index, "quick")?, "ready");
        Ok(())
    }

    #[test]
    fn a_failed_load_makes_the_index_read_the_same_looking_file_again() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let store = SlotStore::new(temp.path().into(), "game".into());
        store.save("quick", None, &fixture()?)?;
        let mut index = opened(&store);
        let path = temp.path().join("slot-quick.ron");
        let modified = fs::metadata(&path)?.modified()?;
        let mut contents = fs::read(&path)?;
        contents[0] = b'?';
        fs::write(&path, contents)?;
        fs::File::options()
            .write(true)
            .open(&path)?
            .set_modified(modified)?;

        assert!(index.load("quick").is_err());
        index.poll();
        index.wait();
        assert_eq!(code(&index, "quick")?, "damaged");
        Ok(())
    }

    #[test]
    fn an_unreadable_directory_does_not_look_like_a_new_game() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("saves");
        fs::write(&root, b"not a directory")?;
        let mut index = opened(&SlotStore::new(root.clone(), "game".into()));
        assert_eq!(code(&index, "quick")?, "unreadable");
        assert!(index.save("quick", None, &fixture()?).is_err());
        assert_eq!(fs::read(&root)?, b"not a directory");

        fs::remove_file(&root)?;
        look(&mut index);
        assert_eq!(code(&index, "quick")?, "missing");
        Ok(())
    }

    #[test]
    fn a_scan_that_breaks_off_does_not_hide_the_files_it_has_found() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let store = SlotStore::new(temp.path().into(), "game".into());
        let mut index = opened(&store);
        store.save("quick", None, &fixture()?)?;
        let (updates, scan) = channel();
        updates.send(Update::Listing(vec![("quick".into(), true)]))?;
        drop(updates);
        index.scan = Some(scan);
        index.poll();
        assert_eq!(code(&index, "quick")?, "unreadable");
        look(&mut index);
        assert_eq!(code(&index, "quick")?, "ready");
        Ok(())
    }
}
