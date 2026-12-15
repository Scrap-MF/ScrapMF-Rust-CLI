//! Audit reproductions and safety regressions. Fixed contracts run by default.
//! Run outstanding failures with `cargo test --locked --test known_regressions -- --ignored`.
#![cfg(target_os = "linux")]
#![allow(clippy::expect_used)]

use std::path::Path;
use std::process::{Command, Output};

use scrapmf::application::scraper::ScrapeRequest;
use scrapmf::providers::Provider;

fn isolated_command(root: &Path) -> Command {
    std::fs::create_dir_all(root.join("tmp")).expect("private temporary root");
    let mut command = Command::new(env!("CARGO_BIN_EXE_scrapmf"));
    command
        .current_dir(root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_DATA_HOME", root.join("data"))
        .env("XDG_STATE_HOME", root.join("state"))
        .env("HOME", root)
        .env("TMPDIR", root.join("tmp"))
        .env("SCRAPMF_NO_INIT", "1")
        .env_remove("SCRAPMF_GALLERY_DL")
        .env_remove("SCRAPMF_GALLERY_DL_PIN")
        .env_remove("SCRAPMF_USE_PYTHON_BACKEND")
        .env_remove("RUST_LOG");
    command
}

fn write_backend(root: &Path, body: &str) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let path = root.join("fake-gallery-dl");
    std::fs::write(&path, format!("#!/usr/bin/env python3\n{body}\n")).expect("write backend");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).expect("chmod");
    path
}

fn diagnostic(output: &Output) -> String {
    format!(
        "status: {:?}\nstdout: {}\nstderr: {}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

#[test]
fn json_dry_run_stdout_is_one_json_document() {
    let root = tempfile::tempdir().expect("tempdir");
    let backend = write_backend(root.path(), "print('https://example.invalid/media.jpg')");
    let output = isolated_command(root.path())
        .args([
            "scrape",
            "https://example.invalid/gallery",
            "--dry-run",
            "--json",
        ])
        .env("SCRAPMF_GALLERY_DL", backend)
        .output()
        .expect("run");
    assert!(output.status.success(), "{}", diagnostic(&output));
    let document = serde_json::from_slice::<serde_json::Value>(&output.stdout);
    assert!(
        document.is_ok(),
        "all stdout must be JSON, not only its final line: {}",
        diagnostic(&output)
    );
}

#[test]
fn missing_named_cookie_profile_never_selects_another_identity() {
    let root = tempfile::tempdir().expect("tempdir");
    let sites = root.path().join("config/scrapmf/sites");
    std::fs::create_dir_all(&sites).expect("sites");
    std::fs::write(
        root.path().join("config/scrapmf/config.toml"),
        "[general]\ncookies_from_browser = 'firefox'\n",
    )
    .expect("config");
    std::fs::write(
        sites.join("instagram.toml"),
        "site = 'instagram'\npattern = 'instagram.com'\ncookie_profile = 'missing-profile'\n",
    )
    .expect("site");
    let marker = root.path().join("backend-invoked");
    let backend = write_backend(
        root.path(),
        "import os\nfrom pathlib import Path\nPath(os.environ['SCRAPMF_TEST_MARKER']).touch()",
    );
    let output = isolated_command(root.path())
        .args(["scrape", "https://www.instagram.com/person/", "--dry-run"])
        .env("SCRAPMF_GALLERY_DL", backend)
        .env("SCRAPMF_TEST_MARKER", &marker)
        .output()
        .expect("run");
    assert!(
        !marker.exists(),
        "invalid explicit identity must fail before launching a backend: {}",
        diagnostic(&output)
    );
    assert!(!output.status.success(), "{}", diagnostic(&output));
}

#[test]
fn tiktok_filter_preserves_the_option_after_a_valueless_flag() {
    let request = ScrapeRequest {
        url: "https://www.tiktok.com/@synthetic".into(),
        extra_args: vec!["--get-urls".into(), "--videos-only".into()],
        ..Default::default()
    };
    let arguments = scrapmf::providers::tikstractormf::Tikstractormf
        .build_args(&request)
        .expect("args");
    assert!(
        arguments.iter().any(|arg| arg == "--videos-only"),
        "filtering a valueless flag must not swallow its neighbor: {arguments:?}"
    );
}

#[test]
fn external_site_edit_invalidates_configuration_cache() {
    // A subprocess isolates environment and the production cache from every
    // other test. No process-wide environment mutation is needed.
    const CHILD: &str = "SCRAPMF_TEST_CACHE_CHILD";
    const COMPLETED: &str = "cache-check-completed";
    if std::env::var_os(CHILD).is_none() {
        let root = tempfile::tempdir().expect("tempdir");
        let mut command = isolated_command(root.path());
        command.env(CHILD, "1").env_remove("SCRAPMF_NO_INIT");
        let output = Command::new(std::env::current_exe().expect("test executable"))
            .args([
                "--exact",
                "external_site_edit_invalidates_configuration_cache",
                "--nocapture",
            ])
            .envs(
                command
                    .get_envs()
                    .filter_map(|(key, value)| value.map(|v| (key, v))),
            )
            .current_dir(root.path())
            .output()
            .expect("isolated cache test");
        assert!(output.status.success(), "{}", diagnostic(&output));
        assert_eq!(
            std::fs::read_to_string(root.path().join(COMPLETED))
                .ok()
                .as_deref(),
            Some("before -> after"),
            "the child must complete the cache assertions, not just exit successfully: {}",
            diagnostic(&output)
        );
        return;
    }

    let config = scrapmf::config::config_path().expect("config path");
    let sites = scrapmf::config::sites_dir().expect("sites path");
    std::fs::create_dir_all(&sites).expect("sites");
    std::fs::write(&config, "[general]\n").expect("config");
    let site = sites.join("instagram.toml");
    std::fs::write(
        &site,
        "site = 'instagram'\npattern = 'instagram.com'\nfilename_template = 'before'\n",
    )
    .expect("initial site");
    let first = scrapmf::config::load().expect("first load");
    assert_eq!(
        first.sites["instagram"].filename_template.as_deref(),
        Some("before")
    );
    // No sleep or timestamp assumptions: only the layered file changes.
    std::fs::write(
        &site,
        "site = 'instagram'\npattern = 'instagram.com'\nfilename_template = 'after'\n",
    )
    .expect("external edit");
    let second = scrapmf::config::load().expect("second load");
    assert_eq!(
        second.sites["instagram"].filename_template.as_deref(),
        Some("after"),
        "a cached config must observe edits to its layered inputs"
    );
    // Created only after both assertions pass, so running zero child tests
    // cannot make the parent pass.
    std::fs::write(COMPLETED, "before -> after").expect("cache assertions completed");
}

#[test]
fn failed_archive_merge_keeps_a_recoverable_working_store() {
    let root = tempfile::tempdir().expect("tempdir");
    let archive = root
        .path()
        .join("config/scrapmf/archive/instagram/person.jsonl");
    let store_marker = root.path().join("working-store-path");
    let backend = write_backend(
        root.path(),
        r#"import os, sqlite3, sys
from pathlib import Path
store = sys.argv[sys.argv.index("--download-archive") + 1]
with sqlite3.connect(store) as db:
    db.execute("INSERT INTO archive(entry) VALUES (?)", ("instagram synthetic-completed",))
Path(os.environ["SCRAPMF_TEST_STORE"]).write_text(store)
# Block consolidation only after preflight has successfully read the archive.
canonical = Path(os.environ["SCRAPMF_TEST_CANONICAL"])
canonical.mkdir(parents=True)
"#,
    );
    let output = isolated_command(root.path())
        .args(["scrape", "https://www.instagram.com/person/", "--output"])
        .arg(root.path().join("media"))
        .env("SCRAPMF_GALLERY_DL", backend)
        .env("SCRAPMF_TEST_STORE", &store_marker)
        .env("SCRAPMF_TEST_CANONICAL", &archive)
        .output()
        .expect("run");
    let store = std::fs::read_to_string(store_marker).expect("backend wrote an archive key");
    // A future fix may retain the original path or publish a recovery store.
    // Check both the original store and SQLite files under managed data.
    let mut stores = vec![std::path::PathBuf::from(store)];
    let mut directories = vec![root.path().join("data"), root.path().join("config")];
    while let Some(directory) = directories.pop() {
        if let Ok(entries) = std::fs::read_dir(directory) {
            for entry in entries {
                let path = entry.expect("entry").path();
                if path.is_dir() {
                    directories.push(path);
                } else if path
                    .extension()
                    .is_some_and(|extension| extension == "sqlite")
                {
                    stores.push(path);
                }
            }
        }
    }
    assert!(
        stores.iter().any(|path| {
            scrapmf::application::archive::drain_cache(path)
                .is_ok_and(|keys| keys.contains("instagram synthetic-completed"))
        }),
        "completed keys must remain recoverable when canonical merge fails: {}",
        diagnostic(&output)
    );
    assert!(
        !output.status.success(),
        "a failed history merge must not be reported as complete success"
    );
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("recover"),
        "the diagnostic must identify the retained recovery store: {}",
        diagnostic(&output)
    );
}

#[test]
fn non_tty_sigint_preserves_completed_archive_entries() {
    interrupted_download("SIGINT", false, false);
}

#[test]
fn json_sigint_preserves_completed_archive_entries() {
    interrupted_download("SIGINT", true, false);
}

#[test]
fn non_tty_sigterm_preserves_completed_archive_entries() {
    interrupted_download("SIGTERM", false, false);
}

#[test]
fn cancellation_with_failed_archive_merge_retains_recovery_and_exit_130() {
    interrupted_download("SIGINT", false, true);
}

#[test]
fn invalid_named_cookie_profile_never_inherits_a_browser() {
    let root = tempfile::tempdir().expect("tempdir");
    let config = root.path().join("config/scrapmf");
    std::fs::create_dir_all(config.join("sites")).expect("sites");
    std::fs::create_dir_all(config.join("cookies")).expect("cookies");
    std::fs::write(
        config.join("config.toml"),
        "[general]\ncookies_from_browser = 'firefox'\n",
    )
    .expect("config");
    std::fs::write(
        config.join("sites/instagram.toml"),
        "site = 'instagram'\npattern = 'instagram.com'\ncookie_profile = 'broken'\n",
    )
    .expect("site");
    std::fs::write(
        config.join("cookies/broken.txt"),
        "invalid synthetic session",
    )
    .expect("broken profile");
    let marker = root.path().join("backend-invoked");
    let backend = write_backend(
        root.path(),
        "import os\nfrom pathlib import Path\nPath(os.environ['SCRAPMF_TEST_MARKER']).touch()",
    );
    let output = isolated_command(root.path())
        .args(["scrape", "https://www.instagram.com/person/", "--dry-run"])
        .env("SCRAPMF_GALLERY_DL", backend)
        .env("SCRAPMF_TEST_MARKER", &marker)
        .output()
        .expect("run");
    assert!(!output.status.success(), "{}", diagnostic(&output));
    assert!(!marker.exists(), "{}", diagnostic(&output));
    assert!(String::from_utf8_lossy(&output.stderr).contains("broken"));
}

#[test]
fn unreadable_archive_prevents_backend_execution() {
    let root = tempfile::tempdir().expect("tempdir");
    let archive = root
        .path()
        .join("config/scrapmf/archive/instagram/person.jsonl");
    std::fs::create_dir_all(&archive).expect("invalid archive directory");
    let marker = root.path().join("backend-invoked");
    let backend = write_backend(
        root.path(),
        "import os\nfrom pathlib import Path\nPath(os.environ['SCRAPMF_TEST_MARKER']).touch()",
    );
    let output = isolated_command(root.path())
        .args(["scrape", "https://www.instagram.com/person/", "--output"])
        .arg(root.path().join("media"))
        .env("SCRAPMF_GALLERY_DL", backend)
        .env("SCRAPMF_TEST_MARKER", &marker)
        .output()
        .expect("run");
    assert!(!output.status.success(), "{}", diagnostic(&output));
    assert!(!marker.exists(), "{}", diagnostic(&output));
    assert!(String::from_utf8_lossy(&output.stderr).contains("read download archive"));
}

#[test]
fn failed_managed_recovery_retains_the_original_private_store() {
    use std::os::unix::fs::PermissionsExt;

    let root = tempfile::tempdir().expect("tempdir");
    // Recovery cannot create a directory beneath this regular file.
    std::fs::write(root.path().join("data"), "blocked storage").expect("block data dir");
    let store_marker = root.path().join("working-store-path");
    let canonical = root
        .path()
        .join("config/scrapmf/archive/instagram/person.jsonl");
    let backend = write_backend(
        root.path(),
        r#"import os, sqlite3, sys
from pathlib import Path
store = sys.argv[sys.argv.index("--download-archive") + 1]
with sqlite3.connect(store) as db:
    db.execute("INSERT INTO archive(entry) VALUES (?)", ("instagram retained-original",))
Path(os.environ["SCRAPMF_TEST_STORE"]).write_text(store)
Path(os.environ["SCRAPMF_TEST_CANONICAL"]).mkdir(parents=True)
"#,
    );
    let output = isolated_command(root.path())
        .args(["scrape", "https://www.instagram.com/person/", "--output"])
        .arg(root.path().join("media"))
        .env("SCRAPMF_GALLERY_DL", backend)
        .env("SCRAPMF_TEST_STORE", &store_marker)
        .env("SCRAPMF_TEST_CANONICAL", &canonical)
        .output()
        .expect("run");
    let store =
        std::path::PathBuf::from(std::fs::read_to_string(store_marker).expect("store path"));
    let retained = store.parent().expect("store parent");
    assert!(
        retained.starts_with(root.path()),
        "test temporaries must remain isolated"
    );
    assert!(!output.status.success(), "{}", diagnostic(&output));
    assert!(
        scrapmf::application::archive::drain_cache(&store)
            .expect("recoverable SQLite")
            .contains("instagram retained-original")
    );
    assert_eq!(
        std::fs::metadata(retained)
            .expect("permissions")
            .permissions()
            .mode()
            & 0o777,
        0o700
    );
    assert!(String::from_utf8_lossy(&output.stderr).contains(&retained.display().to_string()));
}

fn interrupted_download(signal: &str, json: bool, block_merge: bool) {
    let root = tempfile::tempdir().expect("tempdir");
    let ready = root.path().join("ready");
    let backend = write_backend(
        root.path(),
        r#"import json, os, signal, sqlite3, subprocess, sys
from pathlib import Path
store = sys.argv[sys.argv.index("--download-archive") + 1]
with sqlite3.connect(store) as db:
    db.execute("INSERT INTO archive(entry) VALUES (?)", ("instagram synthetic-before-sigint",))
child = subprocess.Popen([sys.executable, "-c", "import signal; signal.pause()"])
if os.environ["SCRAPMF_TEST_BLOCK_MERGE"] == "true":
    Path(os.environ["SCRAPMF_TEST_CANONICAL"]).mkdir(parents=True)
Path(os.environ["SCRAPMF_TEST_READY"]).write_text(json.dumps({"backend": os.getpid(), "descendant": child.pid}))
signal.pause()
"#,
    );
    // A bounded supervisor kills surviving process groups and reaps the CLI,
    // even when the regression leaves the backend alive.
    let driver = r#"
import ctypes, json, os, signal, subprocess, sys, time
# Adopt orphaned grandchildren so the test can reap every synthetic process.
assert ctypes.CDLL(None).prctl(36, 1, 0, 0, 0) == 0
binary, ready, media, requested_signal, json_output = sys.argv[1:]
args = [binary, "scrape", "https://www.instagram.com/person/", "--output", media]
if json_output == "true":
    args.append("--json")
process = subprocess.Popen(
    args,
    stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True)
backend = None
descendant = None
try:
    deadline = time.monotonic() + 10
    while not os.path.exists(ready):
        assert process.poll() is None, "CLI exited before backend became ready"
        assert time.monotonic() < deadline, "backend readiness timed out"
        time.sleep(0.01)
    with open(ready) as marker:
        children = json.load(marker)
        backend, descendant = children["backend"], children["descendant"]
    process.send_signal(getattr(signal, requested_signal))
    process.wait(timeout=5)
    def running(pid):
        try:
            ended, _ = os.waitpid(pid, os.WNOHANG)
            return ended == 0
        except ChildProcessError:
            try:
                os.kill(pid, 0)
                return True
            except ProcessLookupError:
                return False
    print(json.dumps({"exit_code": process.returncode,
        "backend_alive": running(backend), "descendant_alive": running(descendant)}))
finally:
    if backend is not None:
        try:
            os.killpg(backend, signal.SIGKILL)
        except ProcessLookupError:
            pass
    if process.poll() is None:
        os.killpg(process.pid, signal.SIGKILL)
    process.wait()
    for pid in (backend, descendant):
        if pid is not None:
            try:
                os.waitpid(pid, 0)
            except ChildProcessError:
                pass
"#;
    let environment = isolated_command(root.path());
    let output = Command::new("python3")
        .args(["-c", driver, env!("CARGO_BIN_EXE_scrapmf")])
        .arg(&ready)
        .arg(root.path().join("media"))
        .arg(signal)
        .arg(json.to_string())
        .envs(
            environment
                .get_envs()
                .filter_map(|(key, value)| value.map(|v| (key, v))),
        )
        .env("SCRAPMF_GALLERY_DL", backend)
        .env("SCRAPMF_TEST_READY", &ready)
        .env("SCRAPMF_TEST_BLOCK_MERGE", block_merge.to_string())
        .env(
            "SCRAPMF_TEST_CANONICAL",
            root.path()
                .join("config/scrapmf/archive/instagram/person.jsonl"),
        )
        .current_dir(root.path())
        .output()
        .expect("supervisor");
    assert!(output.status.success(), "{}", diagnostic(&output));
    let archive = root
        .path()
        .join("config/scrapmf/archive/instagram/person.jsonl");
    let keys = if block_merge {
        let recovery = root.path().join("data/scrapmf/recovery/archive");
        let stores: Vec<_> = std::fs::read_dir(recovery)
            .expect("recovery directory")
            .map(|entry| entry.expect("recovery entry").path().join("archive.sqlite"))
            .collect();
        assert_eq!(stores.len(), 1, "one retained working store is expected");
        scrapmf::application::archive::drain_cache(&stores[0]).expect("recovery keys")
    } else {
        scrapmf::application::archive::load_keys(&archive).expect("archive")
    };
    assert!(
        keys.contains("instagram synthetic-before-sigint"),
        "SIGINT lost a download committed by the backend before cancellation"
    );
    let result: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("supervisor JSON");
    assert_eq!(result["exit_code"], 130, "{}", diagnostic(&output));
    assert_eq!(result["backend_alive"], false, "{}", diagnostic(&output));
    assert_eq!(result["descendant_alive"], false, "{}", diagnostic(&output));
}
