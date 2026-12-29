use super::*;

#[test]
fn build_checkout_comes_from_cwd_or_the_running_executable() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("source");
    fs::create_dir_all(root.join("xtask"))?;
    fs::create_dir_all(root.join("crates/limb_project"))?;
    for name in [
        "Cargo.toml",
        "project.ron",
        "xtask/Cargo.toml",
        "crates/limb_project/Cargo.toml",
    ] {
        fs::write(root.join(name), "placeholder")?;
    }
    let cwd = temp.path().join("outside");
    let exe = cwd.join("xtask");
    assert_eq!(locate_checkout(&cwd, &exe), None);
    assert_eq!(
        locate_checkout(&root.join("xtask"), &exe),
        Some(root.clone())
    );
    assert_eq!(
        locate_checkout(&cwd, &root.join("target/debug/xtask")),
        Some(root)
    );
    Ok(())
}

#[test]
fn release_builds_hide_the_folders_of_the_building_computer() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let checkout = temp.path().join("Мой движок");
    let flags = release_flags(&checkout);
    let source = checkout.to_str().context("the test folder is UTF-8")?;
    assert!(flags.contains(&format!("--remap-path-prefix={source}=limb")));
    for name in ["=cargo", "=rustup"] {
        assert!(
            flags
                .iter()
                .any(|flag| flag.starts_with("--remap-path-prefix=") && flag.ends_with(name)),
            "{name}: {flags:?}"
        );
    }

    let program = temp.path().join("program");
    fs::write(&program, b"\0\xfflimb/crates/limb_core/src/lib.rs\0")?;
    check_no_source_folders(&checkout, &program)?;
    fs::write(
        &program,
        format!("\0{source}/crates/limb_core/src/lib.rs\0"),
    )?;
    assert!(check_no_source_folders(&checkout, &program).is_err());
    Ok(())
}
