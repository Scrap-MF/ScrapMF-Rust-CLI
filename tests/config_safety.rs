//! Exercise the real startup path in isolated processes, not mocked HashMaps.
#![allow(clippy::expect_used)]
use std::path::Path;
use std::process::Command;

fn run(root: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_scrapmf"))
        .args(args)
        .env("XDG_CONFIG_HOME", root)
        .env("XDG_DATA_HOME", root.join("data"))
        .env("XDG_STATE_HOME", root.join("state"))
        .env_remove("SCRAPMF_NO_INIT")
        .output()
        .expect("run")
}

#[test]
fn corrupt_config_is_not_replaced_by_plugin_update() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("scrapmf/config.toml");
    std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
    let original = "[general\ninvalid syntax";
    std::fs::write(&path, original).expect("write");
    let output = run(dir.path(), &["plugins", "disable", "threads"]);
    assert!(!output.status.success());
    assert_eq!(std::fs::read_to_string(path).expect("read"), original);
}

#[test]
fn home_output_migration_preserves_inline_data_and_plugin_preferences() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("scrapmf/config.toml");
    std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
    let original = r#"
[general]
output_dir = "~"
[plugins]
threads_disabled = true
[custom]
keep = "unknown setting"
[profiles.person]
display_name = "Person"
"#;
    std::fs::write(&path, original).expect("write");
    let output = run(dir.path(), &["plugins", "disable", "threads"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let raw = std::fs::read_to_string(&path).expect("read");
    let doc: toml::Value = toml::from_str(&raw).expect("valid config");
    assert_eq!(doc["plugins"]["threads_disabled"].as_bool(), Some(true));
    assert_eq!(doc["custom"]["keep"].as_str(), Some("unknown setting"));
    assert!(
        path.parent()
            .expect("parent")
            .join("profiles/person.toml")
            .is_file()
    );
}

#[test]
fn invalid_layered_arguments_do_not_reenter_config_loading() {
    let dir = tempfile::tempdir().expect("tempdir");
    let site_dir = dir.path().join("scrapmf/sites");
    std::fs::create_dir_all(&site_dir).expect("mkdir");
    std::fs::write(
        site_dir.join("invalid.toml"),
        "site = 'example'\nextra_args = ['--exec', 'false']\n",
    )
    .expect("write");
    let output = run(dir.path(), &["plugins", "disable", "threads"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
