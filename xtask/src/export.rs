use std::{
    env,
    ffi::OsString,
    fs,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::SystemTime,
};

use anyhow::{Context, Result, bail, ensure};
use limb_package::{Destination, PackageError, RUNTIME, TARGET, export_game, utc_date};
use limb_project::Project;

use crate::ExportOptions;

pub(crate) fn export(options: ExportOptions) -> Result<PathBuf> {
    let project = Project::open(options.project).context("validating the source project")?;
    let destination =
        Destination::for_game(&project, &options.out, options.force).map_err(suggest_force)?;
    let checkout = checkout()?;
    let commit = engine_commit(&checkout)?;
    let (runtime, _) = RUNTIME;
    let [runtime] = build_release(&checkout, &["--package", runtime], [runtime])?;
    export_game(
        &project,
        &destination,
        &runtime,
        &commit,
        &utc_date(SystemTime::now()),
        &mut || true,
    )?;
    Ok(destination.path().to_owned())
}

pub(crate) fn suggest_force(error: PackageError) -> anyhow::Error {
    let exists = matches!(error, PackageError::Exists(_));
    let error = anyhow::Error::from(error);
    if exists {
        error.context("use --force to replace a previous package")
    } else {
        error
    }
}

pub(crate) fn engine_commit(checkout: &Path) -> Result<String> {
    let result = Command::new("git")
        .args(["rev-parse", "--verify", "HEAD"])
        .current_dir(checkout)
        .output()
        .context("running git to identify the engine build")?;
    ensure!(
        result.status.success(),
        "identifying the engine commit failed: {}",
        String::from_utf8_lossy(&result.stderr).trim()
    );
    let commit = String::from_utf8(result.stdout)?.trim().to_owned();
    let changes = Command::new("git")
        .args([
            "diff",
            "--quiet",
            "HEAD",
            "--",
            "Cargo.toml",
            "Cargo.lock",
            "crates",
            "xtask",
        ])
        .current_dir(checkout)
        .status()
        .context("checking for engine source changes")?;
    match changes.code() {
        Some(0) => Ok(commit),
        Some(1) => Ok(format!("{commit}-dirty")),
        _ => bail!("git could not determine whether engine source has local changes"),
    }
}

pub(crate) fn checkout() -> Result<PathBuf> {
    locate_checkout(&env::current_dir()?, &env::current_exe()?)
        .context("run xtask from the engine source checkout")
}

fn locate_checkout(cwd: &Path, executable: &Path) -> Option<PathBuf> {
    cwd.ancestors()
        .chain(executable.parent().into_iter().flat_map(Path::ancestors))
        .find(|path| {
            path.join("Cargo.toml").is_file()
                && path.join("project.ron").is_file()
                && path.join("xtask/Cargo.toml").is_file()
                && path.join("crates/limb_project/Cargo.toml").is_file()
        })
        .map(Path::to_path_buf)
}

pub(crate) fn build_release<const N: usize>(
    checkout: &Path,
    selection: &[&str],
    binaries: [&str; N],
) -> Result<[PathBuf; N]> {
    let cargo = env::var_os("CARGO").unwrap_or_else(|| OsString::from("cargo"));
    let mut command = Command::new(cargo);
    command
        .current_dir(checkout)
        .args(["build", "--locked", "--release", "--target", TARGET])
        .args(selection)
        .args(binaries.iter().flat_map(|bin| ["--bin", *bin]))
        .arg("--message-format=json")
        .stdout(Stdio::piped());
    if TARGET.contains("-apple-darwin") {
        command.env("MACOSX_DEPLOYMENT_TARGET", "14.2");
    }
    add_compiler_flags(&mut command, &release_flags(checkout));
    // The crate with the sources of Luau leaves its internal checks on in
    // release builds. They cost time and keep the paths of those sources.
    let cpp_flags = format!("CXXFLAGS_{}", TARGET.replace('-', "_"));
    let mut flags = env::var_os(&cpp_flags).unwrap_or_default();
    flags.push(" -DNDEBUG");
    command.env(cpp_flags, flags);
    let mut cargo = command.spawn().context("building release binaries")?;
    let output = cargo
        .stdout
        .take()
        .context("capturing Cargo build output")?;
    let mut executables: [Option<PathBuf>; N] = std::array::from_fn(|_| None);
    for line in BufReader::new(output).lines() {
        let line = line?;
        let Ok(message) = serde_json::from_str::<serde_json::Value>(&line) else {
            eprintln!("{line}");
            continue;
        };
        if message["reason"] == "compiler-artifact"
            && let Some(index) = binaries
                .iter()
                .position(|bin| message["target"]["name"] == *bin)
            && let Some(path) = message["executable"].as_str()
        {
            executables[index] = Some(PathBuf::from(path));
        } else if message["reason"] == "compiler-message"
            && let Some(diagnostic) = message["message"]["rendered"].as_str()
        {
            eprint!("{diagnostic}");
        }
    }
    ensure!(cargo.wait()?.success(), "the release build failed");
    for (binary, path) in binaries.into_iter().zip(&executables) {
        ensure!(path.is_some(), "Cargo did not report a {binary} executable");
    }
    Ok(executables.map(|path| path.expect("each release executable was reported")))
}

/// The folders with the compiled sources, and what to call them instead.
fn source_folders(checkout: &Path) -> Vec<(String, &'static str)> {
    let home = |variable, folder| {
        env::var_os(variable)
            .map(PathBuf::from)
            .or_else(|| Some(env::home_dir()?.join(folder)))
    };
    [
        (Some(checkout.to_owned()), "limb"),
        (home("CARGO_HOME", ".cargo"), "cargo"),
        (home("RUSTUP_HOME", ".rustup"), "rustup"),
    ]
    .into_iter()
    .filter_map(|(path, name)| Some((path?.to_str()?.to_owned(), name)))
    .collect()
}

/// Panic messages keep the paths of the sources. Players must not see the
/// folders and the user name of the computer that built the game.
fn release_flags(checkout: &Path) -> Vec<String> {
    let mut flags: Vec<_> = source_folders(checkout)
        .into_iter()
        .map(|(path, name)| format!("--remap-path-prefix={path}={name}"))
        .collect();
    // A clean Windows install should not have to install the VC++
    // redistributable.
    if TARGET.contains("-windows-msvc") {
        flags.push("-Ctarget-feature=+crt-static".into());
    }
    flags
}

/// Refuse to give away a program that still names the folders of its sources.
pub(crate) fn check_no_source_folders(checkout: &Path, program: &Path) -> Result<()> {
    let contents = fs::read(program).with_context(|| format!("reading {}", program.display()))?;
    let contents = String::from_utf8_lossy(&contents);
    for (folder, _) in source_folders(checkout) {
        ensure!(
            !contents.contains(&folder),
            "{} contains the path {folder}. If its C++ libraries were built by an older version \
             of this command, run `cargo clean --release --target {TARGET}` and try again",
            program.display()
        );
    }
    Ok(())
}

/// Match Cargo's precedence and preserve existing compiler flags.
fn add_compiler_flags(command: &mut Command, flags: &[String]) {
    const SEPARATOR: &str = "\u{1f}";
    let target_flags = format!(
        "CARGO_TARGET_{}_RUSTFLAGS",
        TARGET.replace('-', "_").to_ascii_uppercase()
    );
    let existing = env::var("CARGO_ENCODED_RUSTFLAGS").ok().or_else(|| {
        let flags = env::var("RUSTFLAGS").or_else(|_| env::var(target_flags));
        Some(
            flags
                .ok()?
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(SEPARATOR),
        )
    });
    if let Some(existing) = existing {
        // Unlike RUSTFLAGS, this variable allows spaces in a path.
        let all: Vec<_> = existing
            .split(SEPARATOR)
            .filter(|flag| !flag.is_empty())
            .chain(flags.iter().map(String::as_str))
            .collect();
        command.env("CARGO_ENCODED_RUSTFLAGS", all.join(SEPARATOR));
    } else {
        command.args(["--config", &format!("target.{TARGET}.rustflags={flags:?}")]);
    }
}

#[cfg(test)]
mod tests;
