#![cfg(unix)]
#![allow(clippy::expect_used)]
use std::os::unix::fs::PermissionsExt;

#[test]
fn failed_backend_still_commits_completed_downloads() {
    let dir = tempfile::tempdir().expect("tempdir");
    let backend = dir.path().join("fake-gallery-dl");
    std::fs::write(&backend, r#"#!/usr/bin/env python3
import sys, sqlite3
if "--version" in sys.argv:
    print("1.32.19")
    sys.exit(0)
archive = sys.argv[sys.argv.index("--download-archive") + 1]
with sqlite3.connect(archive) as db:
    db.execute("INSERT OR IGNORE INTO archive(entry) VALUES (?)", ("instagram completed-before-failure",))
print("synthetic backend failure", file=sys.stderr)
sys.exit(1)
"#).expect("fake backend");
    std::fs::set_permissions(&backend, std::fs::Permissions::from_mode(0o700)).expect("chmod");
    let config = dir.path().join("config");
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_scrapmf"))
        .args(["scrape", "https://www.instagram.com/person/", "--output"])
        .arg(dir.path().join("media"))
        .env("SCRAPMF_GALLERY_DL", backend)
        .env("XDG_CONFIG_HOME", &config)
        .env("XDG_DATA_HOME", dir.path().join("data"))
        .env("XDG_STATE_HOME", dir.path().join("state"))
        .env_remove("SCRAPMF_NO_INIT")
        .output()
        .expect("run");
    assert!(!output.status.success());
    let archive = config.join("scrapmf/archive/instagram/person.jsonl");
    let keys = scrapmf::application::archive::load_keys(&archive).expect("read archive");
    assert!(
        keys.contains("instagram completed-before-failure"),
        "completed download lost: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn no_archive_overrides_site_setting_and_preserves_private_output_permissions() {
    let dir = tempfile::tempdir().expect("tempdir");
    let backend = dir.path().join("fake-gallery-dl");
    std::fs::write(&backend, "#!/usr/bin/env python3\nimport sys\nsys.exit(42 if '--download-archive' in sys.argv or '--archive' in sys.argv else 0)\n").expect("backend");
    std::fs::set_permissions(&backend, std::fs::Permissions::from_mode(0o700)).expect("chmod");
    let config = dir.path().join("config");
    let sites = config.join("scrapmf/sites");
    std::fs::create_dir_all(&sites).expect("sites");
    let explicit_archive = dir.path().join("explicit.sqlite");
    std::fs::write(
        sites.join("instagram.toml"),
        format!(
            "site = 'instagram'\npattern = 'instagram.com'\narchive = '{}'\n",
            explicit_archive.display()
        ),
    )
    .expect("site");
    let media = dir.path().join("media");
    std::fs::create_dir(&media).expect("media");
    std::fs::set_permissions(&media, std::fs::Permissions::from_mode(0o700)).expect("chmod");
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_scrapmf"))
        .args([
            "scrape",
            "https://www.instagram.com/person/",
            "--no-archive",
            "--output",
        ])
        .arg(&media)
        .env("SCRAPMF_GALLERY_DL", backend)
        .env("XDG_CONFIG_HOME", &config)
        .env("XDG_DATA_HOME", dir.path().join("data"))
        .env("XDG_STATE_HOME", dir.path().join("state"))
        .env_remove("SCRAPMF_NO_INIT")
        .output()
        .expect("run");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!explicit_archive.exists());
    assert_eq!(
        std::fs::metadata(media)
            .expect("metadata")
            .permissions()
            .mode()
            & 0o777,
        0o700
    );
}
