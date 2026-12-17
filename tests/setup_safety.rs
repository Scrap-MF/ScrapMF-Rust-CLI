#![cfg(target_os = "linux")]
#![allow(clippy::expect_used)]

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output};

fn run_setup_with(root: &Path, python_body: &str, yes: bool, pin: &str) -> Output {
    let bin = root.join("fake-bin");
    std::fs::create_dir_all(&bin).expect("fake PATH");
    let python = bin.join("python");
    std::fs::write(
        &python,
        format!("#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$SETUP_PYTHON_CALLS\"\n{python_body}\n"),
    )
    .expect("fake python");
    std::fs::set_permissions(&python, std::fs::Permissions::from_mode(0o700)).expect("chmod");

    let mut command = Command::new(env!("CARGO_BIN_EXE_scrapmf"));
    command.arg("setup");
    if yes {
        command.arg("--yes");
    }
    command
        .env("HOME", root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_DATA_HOME", root.join("data"))
        .env("XDG_STATE_HOME", root.join("state"))
        .env("PATH", &bin)
        .env("SETUP_PYTHON_CALLS", root.join("python-calls"))
        .env("SCRAPMF_GALLERY_DL_PIN", pin)
        .env_remove("SCRAPMF_GALLERY_DL")
        .env_remove("SCRAPMF_USE_PYTHON_BACKEND")
        .env("SCRAPMF_NO_INIT", "1")
        .output()
        .expect("run setup")
}

fn run_setup(root: &Path, python_body: &str) -> Output {
    run_setup_with(root, python_body, true, "1.33.0-dev")
}

#[test]
fn successful_fake_python_without_gallery_dl_does_not_report_setup_success() {
    let root = tempfile::tempdir().expect("tempdir");
    let output = run_setup(root.path(), "exit 0");
    assert!(!output.status.success());
    let calls = std::fs::read_to_string(root.path().join("python-calls")).expect("python called");
    assert!(calls.starts_with("-m pip install "), "{calls}");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(text.contains("not found on PATH"), "{text}");
}

#[test]
fn failed_fake_python_install_fails_setup() {
    let root = tempfile::tempdir().expect("tempdir");
    let output = run_setup(root.path(), "exit 22");
    assert!(!output.status.success());
    let calls = std::fs::read_to_string(root.path().join("python-calls")).expect("python called");
    assert!(calls.starts_with("-m pip install "), "{calls}");
    assert!(!root.path().join("data/scrapmf/bin/yt-dlp").exists());
}

#[test]
fn cancelling_managed_gallery_dl_install_is_not_reported_as_success() {
    let root = tempfile::tempdir().expect("tempdir");
    let output = run_setup_with(root.path(), "exit 0", false, "1.33.0");

    assert!(!output.status.success());
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(text.contains("setup cancelled by user"), "{text}");
    assert!(!root.path().join("python-calls").exists());
    assert!(!root.path().join("data/scrapmf/bin/yt-dlp").exists());
}

#[test]
fn cancelling_yt_dlp_install_into_current_venv_is_not_success() {
    let root = tempfile::tempdir().expect("tempdir");
    let gallery_dl = root.path().join("data/scrapmf/venv/bin/gallery-dl");
    std::fs::create_dir_all(gallery_dl.parent().expect("venv bin")).expect("venv");
    std::fs::write(&gallery_dl, "#!/bin/sh\necho 1.33.0\n").expect("gallery-dl fixture");
    std::fs::set_permissions(&gallery_dl, std::fs::Permissions::from_mode(0o700))
        .expect("chmod gallery-dl");

    let output = run_setup_with(root.path(), "exit 0", false, "1.33.0");
    assert!(!output.status.success());
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(text.contains("setup cancelled by user"), "{text}");
    assert!(!root.path().join("python-calls").exists());
    assert!(!root.path().join("data/scrapmf/bin/yt-dlp").exists());
}
