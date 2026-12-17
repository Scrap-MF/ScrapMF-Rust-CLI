#![cfg(target_os = "linux")]
#![allow(clippy::expect_used)]

use std::path::Path;
use std::process::Command;

fn list_plugins(root: &Path) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_scrapmf"))
        .args(["plugins", "list"])
        .env("HOME", root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_DATA_HOME", root.join("data"))
        .env("XDG_STATE_HOME", root.join("state"))
        .env("SCRAPMF_NO_INIT", "1")
        .output()
        .expect("run plugin list")
}

#[test]
fn venv_directories_without_entrypoints_or_markers_are_not_enabled() {
    let root = tempfile::tempdir().expect("tempdir");
    for plugin in ["threads", "tiktok"] {
        std::fs::create_dir_all(
            root.path()
                .join(format!("data/scrapmf/plugins/{plugin}/venv")),
        )
        .expect("incomplete venv");
    }

    let output = list_plugins(root.path());
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("threads:   NotInstalled"), "{stdout}");
    assert!(stdout.contains("tiktok:    NotInstalled"), "{stdout}");
}

#[test]
fn complete_prior_plugin_installations_remain_enabled() {
    let root = tempfile::tempdir().expect("tempdir");
    for (plugin, executable, version) in [
        ("threads", "threadstractormf", "1.4.0"),
        ("tiktok", "tikstractormf", "1.6.0"),
    ] {
        let plugin_dir = root.path().join(format!("data/scrapmf/plugins/{plugin}"));
        let bin = plugin_dir.join("venv/bin").join(executable);
        std::fs::create_dir_all(bin.parent().expect("bin parent")).expect("bin dir");
        std::fs::write(bin, "prior entry point").expect("entry point");
        std::fs::write(plugin_dir.join("version"), version).expect("version marker");
    }

    let output = list_plugins(root.path());
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("threads:   Enabled(\"1.4.0\")"), "{stdout}");
    assert!(stdout.contains("tiktok:    Enabled(\"1.6.0\")"), "{stdout}");
}
