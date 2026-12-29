//! Stage every replacement before publishing a related set of project files.

use std::{
    collections::BTreeSet,
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use tempfile::NamedTempFile;

/// Walk actual project directories so both reads and writes stay confined.
pub(crate) fn contained_file(root: &Path, relative: &Path, create: bool) -> Result<PathBuf> {
    walk(root, relative, create.then(Vec::new).as_mut())
}

/// Folders that are not there are made and listed in `made`, if it is given.
fn walk(root: &Path, relative: &Path, mut made: Option<&mut Vec<PathBuf>>) -> Result<PathBuf> {
    let root = root
        .canonicalize()
        .with_context(|| format!("opening {}", root.display()))?;
    let mut out = root.clone();
    for part in relative.parent().context("missing file directory")? {
        let dir = out.join(part);
        match fs::symlink_metadata(&dir) {
            Ok(_) => {
                let canonical = dir.canonicalize()?;
                ensure!(
                    canonical.is_dir() && canonical.starts_with(&root),
                    "directory escapes project: {}",
                    dir.display()
                );
                out = canonical;
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                if let Some(made) = &mut made {
                    fs::create_dir(&dir).with_context(|| format!("creating {}", dir.display()))?;
                    made.push(dir.clone());
                }
                out = dir;
            }
            Err(err) => return Err(err).with_context(|| format!("reading {}", dir.display())),
        }
    }
    let file = out.join(relative.file_name().context("missing filename")?);
    match fs::symlink_metadata(&file) {
        Ok(meta) => ensure!(
            meta.file_type().is_file(),
            "not a regular project file: {}",
            file.display()
        ),
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => return Err(err).with_context(|| format!("reading {}", file.display())),
    }
    Ok(file)
}

/// Write a file that is not there yet. Returns false, and leaves the contents
/// alone, when it is.
pub(crate) fn create_file(root: &Path, relative: &Path, contents: &[u8]) -> Result<bool> {
    let path = contained_file(root, relative, true)?;
    let folder = path.parent().context("missing file directory")?;
    let mut file = NamedTempFile::new_in(folder)
        .with_context(|| format!("creating a file in {}", folder.display()))?;
    file.write_all(contents)?;
    file.as_file().sync_all()?;
    match file.persist_noclobber(&path) {
        Ok(_) => Ok(true),
        Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => Ok(false),
        Err(error) => Err(error.error).with_context(|| format!("creating {}", path.display())),
    }
}

struct Staged {
    path: PathBuf,
    replacement: NamedTempFile,
    backup: Option<NamedTempFile>,
}

pub(crate) fn write_set(outputs: Vec<(PathBuf, Vec<u8>)>) -> Result<()> {
    let mut destinations = BTreeSet::new();
    for (path, _) in &outputs {
        ensure!(
            destinations.insert(path),
            "multiple edits target {}",
            path.display()
        );
    }
    publish_set(stage_set(outputs)?).map(drop)
}

fn stage_set(outputs: Vec<(PathBuf, Vec<u8>)>) -> Result<Vec<Staged>> {
    outputs
        .into_iter()
        .map(|(path, source)| stage(path, |file| Ok(file.write_all(&source)?)))
        .collect()
}

fn stage(path: PathBuf, write: impl FnOnce(&mut NamedTempFile) -> Result<()>) -> Result<Staged> {
    let parent = path.parent().context("document file has no parent")?;
    let temp =
        || NamedTempFile::new_in(parent).with_context(|| format!("staging {}", path.display()));
    let mut replacement = temp()?;
    write(&mut replacement)?;
    replacement.as_file().sync_all()?;
    let backup = match File::open(&path) {
        Ok(mut original) => {
            let mut backup = temp()?;
            io::copy(&mut original, &mut backup)?;
            backup.as_file().sync_all()?;
            Some(backup)
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => None,
        Err(err) => return Err(err).with_context(|| format!("backing up {}", path.display())),
    };
    Ok(Staged {
        path,
        replacement,
        backup,
    })
}

/// Written files, each with the one it has replaced.
type Published = Vec<(PathBuf, Option<NamedTempFile>)>;

/// What a copy has put into the project.
pub(crate) struct Copied {
    files: Published,
    folders: Vec<PathBuf>,
}

impl Copied {
    /// Leave the project as it was before the copy.
    pub(crate) fn undo(self) -> Result<()> {
        let restored = roll_back(self.files);
        remove_folders(&self.folders);
        restored
    }
}

fn remove_folders(made: &[PathBuf]) {
    for folder in made.iter().rev() {
        if let Err(error) = fs::remove_dir(folder) {
            tracing::warn!(folder = %folder.display(), %error, "Could not remove an empty folder");
        }
    }
}

/// Copy files from outside into the project, each to its path from `root`:
/// all of them or none. After a failure the folders made for them go too.
/// Only the contents are copied, so a download mark stays behind.
pub(crate) fn copy_set(root: &Path, files: &[(PathBuf, PathBuf)]) -> Result<Copied> {
    let mut made = Vec::new();
    let copied = (|| {
        let mut destinations = BTreeSet::new();
        let mut staged = Vec::with_capacity(files.len());
        for (source, relative) in files {
            let path = walk(root, relative, Some(&mut made))?;
            ensure!(
                destinations.insert(path.clone()),
                "two files are copied to {}",
                path.display()
            );
            staged.push(stage(path, |file| copy_contents(source, file))?);
        }
        publish_set(staged)
    })();
    match copied {
        Ok(files) => Ok(Copied {
            files,
            folders: made,
        }),
        Err(error) => {
            remove_folders(&made);
            Err(error)
        }
    }
}

fn copy_contents(source: &Path, file: &mut NamedTempFile) -> Result<()> {
    let mut copy = || -> io::Result<()> {
        io::copy(&mut File::open(source)?, file)?;
        // A temporary file is private to its owner; an asset is not.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.as_file()
                .set_permissions(fs::Permissions::from_mode(0o644))?;
        }
        Ok(())
    };
    copy().with_context(|| format!("copying {}", source.display()))
}

fn publish_set(staged: Vec<Staged>) -> Result<Published> {
    let mut published = Published::new();
    for Staged {
        path,
        replacement,
        backup,
    } in staged
    {
        let publish = if backup.is_some() {
            replacement.persist(&path)
        } else {
            replacement.persist_noclobber(&path)
        };
        if let Err(failure) = publish {
            let mut error =
                anyhow::Error::new(failure.error).context(format!("replacing {}", path.display()));
            if let Err(rollback) = roll_back(published) {
                error = error.context(rollback);
            }
            return Err(error);
        }
        published.push((path, backup));
    }
    Ok(published)
}

/// Bring back every file that was replaced and remove the new ones.
fn roll_back(published: Published) -> Result<()> {
    let mut errors = Vec::new();
    for (written, backup) in published.into_iter().rev() {
        let result = if let Some(original) = backup {
            match original.persist(&written) {
                Ok(_) => Ok(()),
                Err(err) => {
                    // Retain original on disk if the destination
                    // has become unwritable even during rollback.
                    let (error, file) = (err.error, err.file);
                    let retained = match file.keep() {
                        Ok((_, retained)) => {
                            format!("; original retained at {}", retained.display())
                        }
                        Err(_) => "; could not retain original".to_owned(),
                    };
                    Err(format!("{error}{retained}"))
                }
            }
        } else {
            fs::remove_file(&written).map_err(|err| err.to_string())
        };
        if let Err(err) = result {
            errors.push(format!("{}: {err}", written.display()));
        }
    }
    ensure!(errors.is_empty(), "rollback failed: {}", errors.join("; "));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failing_to_publish_a_later_file_restores_the_originals() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let first = temp.path().join("first.ftl");
        let later = temp.path().join("later.ron");
        fs::write(&first, "original")?;
        let staged = stage_set(vec![
            (first.clone(), b"replacement".to_vec()),
            (later.clone(), b"new graph".to_vec()),
        ])?;
        // Simulate another process making the destination unusable after all
        // bytes and backups were staged, but before publication ran.
        fs::create_dir(&later)?;
        assert!(publish_set(staged).is_err());
        assert_eq!(fs::read_to_string(&first)?, "original");
        assert!(later.is_dir());
        Ok(())
    }

    #[test]
    fn a_failed_copy_leaves_no_files_and_no_folders() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let outside = tempfile::tempdir()?;
        let source = outside.path().join("a.wav");
        fs::write(&source, "new")?;
        fs::create_dir(temp.path().join("audio"))?;
        fs::write(temp.path().join("audio/a.wav"), "old")?;
        // The last file cannot be read, so the first two must not stay.
        let result = copy_set(
            temp.path(),
            &[
                (source.clone(), "audio/a.wav".into()),
                (source, "audio/deep/er/b.wav".into()),
                (outside.path().join("gone.wav"), "sounds/c.wav".into()),
            ],
        );
        let error = result.err().context("a missing source")?;
        assert!(format!("{error:#}").contains("gone.wav"), "{error:#}");
        assert_eq!(fs::read_to_string(temp.path().join("audio/a.wav"))?, "old");
        assert_eq!(fs::read_dir(temp.path())?.count(), 1);
        assert_eq!(fs::read_dir(temp.path().join("audio"))?.count(), 1);
        Ok(())
    }

    #[test]
    fn a_copy_can_be_taken_back() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let outside = tempfile::tempdir()?;
        let source = outside.path().join("a.wav");
        fs::write(&source, "new")?;
        fs::create_dir(temp.path().join("audio"))?;
        let old = temp.path().join("audio/a.wav");
        fs::write(&old, "old")?;
        let copied = copy_set(
            temp.path(),
            &[
                (source.clone(), "audio/a.wav".into()),
                (source, "audio/deep/er/b.wav".into()),
            ],
        )?;
        assert_eq!(fs::read_to_string(&old)?, "new");
        assert!(temp.path().join("audio/deep/er/b.wav").is_file());
        copied.undo()?;
        assert_eq!(fs::read_to_string(&old)?, "old");
        assert_eq!(fs::read_dir(temp.path().join("audio"))?.count(), 1);
        Ok(())
    }
}
