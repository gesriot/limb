use std::path::{Path, PathBuf};

use limb_project::Project;
use winit::window::Window;

use crate::LaunchError;

/// Select a directory using the desktop's file chooser. Closing it cancels.
pub fn pick_project_folder(parent: Option<&Window>) -> Option<PathBuf> {
    pick_folder(parent, "Open Project Folder", false, None)
}

/// Select where the folder of an exported game goes, starting from `last`.
pub fn pick_export_folder(parent: Option<&Window>, last: Option<&Path>) -> Option<PathBuf> {
    pick_folder(parent, "Choose Where to Put the Game", true, last)
}

/// Select files to copy into the project. Closing the chooser selects none.
#[cfg(any(windows, target_os = "macos"))]
pub fn pick_files(parent: Option<&Window>) -> Vec<PathBuf> {
    // No filter by type: the editor explains what to do with other files.
    let mut dialog = rfd::FileDialog::new().set_title(PICK_FILES);
    if let Some(parent) = parent {
        dialog = dialog.set_parent(parent);
    }
    dialog.pick_files().unwrap_or_default()
}

const PICK_FILES: &str = "Import Files into the Project";

/// Select the root for a new project. The folder's name is used as its
/// display name; callers with explicit name/ID fields can use Project::create.
pub fn create_project(parent: Option<&Window>) -> Result<Option<Project>, LaunchError> {
    let Some(folder) = pick_new_project_folder(parent) else {
        return Ok(None);
    };
    let name = folder_name(&folder).ok_or_else(|| LaunchError::FolderName(folder.clone()))?;
    Ok(Some(Project::create(&folder, name, None)?))
}

pub(crate) fn folder_name(path: &Path) -> Option<&str> {
    path.file_name()?.to_str()
}

pub(crate) fn pick_new_project_folder(parent: Option<&Window>) -> Option<PathBuf> {
    pick_folder(parent, "Choose a Folder for the New Project", true, None)
}

#[cfg(any(windows, target_os = "macos"))]
fn pick_folder(
    parent: Option<&Window>,
    title: &str,
    create: bool,
    start: Option<&Path>,
) -> Option<PathBuf> {
    let mut dialog = rfd::FileDialog::new()
        .set_title(title)
        .set_can_create_directories(create);
    if let Some(start) = start {
        dialog = dialog.set_directory(dunce::simplified(start));
    }
    if let Some(parent) = parent {
        dialog = dialog.set_parent(parent);
    }
    dialog.pick_folder()
}

#[cfg(any(windows, target_os = "macos"))]
pub(crate) const fn has_folder_picker() -> bool {
    true
}

/// Show a native error message even when there is no terminal or engine window.
#[cfg(any(windows, target_os = "macos"))]
pub fn show_error(parent: Option<&Window>, title: &str, description: &str) {
    let mut dialog = rfd::MessageDialog::new()
        .set_title(title)
        .set_description(description)
        .set_level(rfd::MessageLevel::Error);
    if let Some(parent) = parent {
        dialog = dialog.set_parent(parent);
    }
    dialog.show();
}

// Linux is a developer/CI target. Use an installed native picker if present,
// but keep the bundled project chooser independent of GTK and D-Bus services.
#[cfg(not(any(windows, target_os = "macos")))]
use std::process::{Command, Output};

#[cfg(not(any(windows, target_os = "macos")))]
fn pick_folder(
    _parent: Option<&Window>,
    title: &str,
    _create: bool,
    start: Option<&Path>,
) -> Option<PathBuf> {
    let start = start.and_then(Path::to_str).unwrap_or(".");
    chosen_paths(
        &[
            "--file-selection",
            "--directory",
            "--title",
            title,
            "--filename",
            &format!("{start}/"),
        ],
        &["--title", title, "--getexistingdirectory", start],
    )
    .pop()
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn pick_files(_parent: Option<&Window>) -> Vec<PathBuf> {
    chosen_paths(
        &[
            "--file-selection",
            "--multiple",
            "--separator",
            "\n",
            "--title",
            PICK_FILES,
        ],
        &[
            "--title",
            PICK_FILES,
            "--multiple",
            "--separate-output",
            "--getopenfilename",
            ".",
        ],
    )
}

/// Run the chooser that is installed. It prints one path on a line.
#[cfg(not(any(windows, target_os = "macos")))]
fn chosen_paths(zenity: &[&str], kdialog: &[&str]) -> Vec<PathBuf> {
    let Some(output) =
        command_output("zenity", zenity).or_else(|| command_output("kdialog", kdialog))
    else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    output
        .stdout
        .split(|&byte| byte == b'\n')
        .filter(|line| !line.is_empty())
        .filter_map(path_from)
        .collect()
}

#[cfg(all(unix, not(target_os = "macos")))]
fn path_from(line: &[u8]) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    Some(std::ffi::OsStr::from_bytes(line).into())
}

#[cfg(not(any(unix, windows)))]
fn path_from(line: &[u8]) -> Option<PathBuf> {
    std::str::from_utf8(line).ok().map(PathBuf::from)
}

#[cfg(not(any(windows, target_os = "macos")))]
pub(crate) fn has_folder_picker() -> bool {
    std::env::var_os("PATH").is_some_and(|path| {
        std::env::split_paths(&path)
            .any(|base| base.join("zenity").is_file() || base.join("kdialog").is_file())
    })
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn show_error(_parent: Option<&Window>, title: &str, description: &str) {
    let message = format!("{title}\n\n{description}");
    if !command_output(
        "zenity",
        &["--error", "--title", title, "--text", description],
    )
    .or_else(|| command_output("kdialog", &["--title", title, "--error", description]))
    .or_else(|| command_output("xmessage", &["-title", title, "-buttons", "OK:0", &message]))
    .is_some_and(|output| output.status.success())
    {
        eprintln!("{title}: {description}");
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
fn command_output(program: &str, args: &[&str]) -> Option<Output> {
    Command::new(program).args(args).output().ok()
}
