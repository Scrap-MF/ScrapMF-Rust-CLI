#![cfg(target_os = "linux")]
#![allow(clippy::expect_used)]

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output};

fn command(root: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_scrapmf"));
    command
        .args(args)
        .current_dir(root)
        .env("HOME", root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_DATA_HOME", root.join("data"))
        .env("XDG_STATE_HOME", root.join("state"))
        .env("TMPDIR", root)
        .env("SCRAPMF_NO_INIT", "1")
        .env("SCRAPMF_GALLERY_DL", root.join("gallery-dl"));
    command
}

fn seed(root: &Path, relative: &str, content: &str) {
    let path = root.join("config/scrapmf").join(relative);
    std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
    std::fs::write(path, content).expect("config");
}

fn scrape(root: &Path, extra: &[&str]) -> Output {
    let backend = root.join("gallery-dl");
    std::fs::write(&backend, "#!/bin/sh\nprintf invoked > backend-invoked\n").expect("backend");
    std::fs::set_permissions(&backend, std::fs::Permissions::from_mode(0o700)).expect("chmod");
    command(
        root,
        &["scrape", "https://example.invalid/gallery", "--dry-run"],
    )
    .args(extra)
    .output()
    .expect("CLI")
}

#[test]
fn malformed_site_never_silently_falls_back_to_defaults() {
    let root = tempfile::tempdir().expect("tempdir");
    seed(root.path(), "sites/private.toml", "cookie_profile = [\n");
    let output = scrape(root.path(), &[]);
    assert!(!output.status.success());
    assert!(!root.path().join("backend-invoked").exists());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("private.toml"), "{stderr}");
}

#[test]
fn invalid_arguments_are_reported_without_erasing_valid_preferences() {
    let root = tempfile::tempdir().expect("tempdir");
    seed(root.path(), "config.toml", "[general]\nlanguage = 'es'\n");
    seed(
        root.path(),
        "sites/rejected.toml",
        "site = 'example'\nextra_args = ['--exec', 'synthetic-secret']\n",
    );
    let output = command(root.path(), &["plugins", "disable", "threads"])
        .output()
        .expect("CLI");
    assert!(output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("rejected.toml"), "{stderr}");
    assert!(!stderr.contains("synthetic-secret"));
    let raw =
        std::fs::read_to_string(root.path().join("config/scrapmf/config.toml")).expect("config");
    let cfg: toml::Value = toml::from_str(&raw).expect("TOML");
    assert_eq!(cfg["general"]["language"].as_str(), Some("es"));
}

#[test]
fn explicit_unknown_preset_fails_before_execution() {
    let root = tempfile::tempdir().expect("tempdir");
    let output = scrape(root.path(), &["--preset", "does-not-exist"]);
    assert!(!output.status.success());
    assert!(!root.path().join("backend-invoked").exists());
}

#[test]
fn unrelated_broken_profile_is_visible_without_blocking_direct_urls() {
    let root = tempfile::tempdir().expect("tempdir");
    seed(root.path(), "profiles/broken.toml", "accounts = [\n");
    let output = scrape(root.path(), &[]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stderr).contains("broken.toml"));
}

#[test]
fn valid_explicit_site_can_be_used_beside_a_rejected_named_layer() {
    let root = tempfile::tempdir().expect("tempdir");
    seed(root.path(), "sites/broken.toml", "cookie_profile = [\n");
    seed(
        root.path(),
        "sites/good.toml",
        "site = 'example'\npattern = 'example.invalid'\n",
    );
    let output = scrape(root.path(), &["--preset", "good"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(root.path().join("backend-invoked").exists());
    assert!(String::from_utf8_lossy(&output.stderr).contains("broken.toml"));
}

#[test]
fn directory_symlink_cycles_are_diagnosed_instead_of_followed() {
    let root = tempfile::tempdir().expect("tempdir");
    seed(
        root.path(),
        "sites/good.toml",
        "site = 'example'\npattern = 'example.invalid'\n",
    );
    let sites = root.path().join("config/scrapmf/sites");
    std::os::unix::fs::symlink(&sites, sites.join("loop")).expect("symlink");
    let output = scrape(root.path(), &[]);
    assert!(!output.status.success());
    assert!(!root.path().join("backend-invoked").exists());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("loop"), "{stderr}");
}

#[test]
fn malformed_task_is_reported_by_doctor() {
    let root = tempfile::tempdir().expect("tempdir");
    seed(root.path(), "tasks/broken.toml", "accounts = [\n");
    let output = command(root.path(), &["doctor", "--json"])
        .output()
        .expect("CLI");
    let doc: serde_json::Value = serde_json::from_slice(&output.stdout).expect("one JSON document");
    assert!(doc["lines"].as_array().expect("lines").iter().any(|line| {
        line["text"]
            .as_str()
            .is_some_and(|text| text.contains("broken.toml"))
    }));
}

#[test]
fn site_and_preset_domain_patterns_do_not_match_query_strings() {
    let mut cfg = scrapmf::config::Config::default();
    cfg.sites.insert(
        "instagram".into(),
        scrapmf::config::Site {
            pattern: Some("instagram.com".into()),
            cookie_profile: Some("private".into()),
            ..Default::default()
        },
    );
    cfg.presets.insert(
        "instagram".into(),
        scrapmf::config::Preset {
            pattern: Some("instagram.com".into()),
            ..Default::default()
        },
    );
    for url in [
        "https://example.invalid/?url=instagram.com",
        "https://instagram.com.example.invalid/person",
    ] {
        assert!(scrapmf::config::resolve_site(url, None, &cfg).is_none());
        assert!(scrapmf::config::resolve_preset(url, None, &cfg).is_none());
    }
}

#[test]
fn overlapping_sites_choose_the_most_specific_pattern_then_name() {
    let mut cfg = scrapmf::config::Config::default();
    for (name, pattern) in [
        ("generic", "example.invalid"),
        ("z-specific", "https://example.invalid/gallery"),
        ("a-specific", "https://example.invalid/gallery"),
    ] {
        cfg.sites.insert(
            name.into(),
            scrapmf::config::Site {
                pattern: Some(pattern.into()),
                ..Default::default()
            },
        );
    }
    let (name, _) =
        scrapmf::config::resolve_site("https://example.invalid/gallery/person", None, &cfg)
            .expect("site");
    assert_eq!(name, "a-specific");
}
