#![cfg(target_os = "linux")]
#![allow(clippy::expect_used)]

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

fn cli(root: &Path, url: &str) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_scrapmf"));
    command
        .current_dir(root)
        .args(["scrape", url, "--no-archive", "--json", "--output"])
        .arg(root.join("media"))
        .env("HOME", root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_DATA_HOME", root.join("data"))
        .env("XDG_STATE_HOME", root.join("state"))
        .env("TMPDIR", root)
        .env("SCRAPMF_NO_INIT", "1")
        .env_remove("SCRAPMF_GALLERY_DL")
        .env_remove("SCRAPMF_GALLERY_DL_PIN")
        .env_remove("SCRAPMF_USE_PYTHON_BACKEND");
    command
}

fn script(path: &Path, body: &str) {
    std::fs::create_dir_all(path.parent().expect("parent")).expect("directory");
    std::fs::write(path, format!("#!/bin/sh\n{body}\n")).expect("script");
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).expect("chmod");
}

#[test]
fn manual_resume_cannot_shorten_server_deadline() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path();
    let backend = root.join("gallery-dl");
    script(&backend, "echo 'HTTP Error 429; Retry-After: 3600' >&2");
    let run = cli(root, "https://www.instagram.com/example/")
        .env("SCRAPMF_GALLERY_DL", &backend)
        .output()
        .expect("run");
    assert!(!run.status.success());
    let safety = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_scrapmf"))
            .env("XDG_CONFIG_HOME", root.join("config"))
            .arg("safety")
            .args(args)
            .output()
            .expect("safety")
    };
    let list = safety(&["list"]);
    let rows = String::from_utf8_lossy(&list.stdout);
    assert!(rows.contains("Retry-After until"));
    let resume = safety(&["resume", rows.split_whitespace().next().expect("id")]);
    assert!(!resume.status.success());
    assert!(String::from_utf8_lossy(&resume.stderr).contains("Retry-After"));
    assert_eq!(list.stdout, safety(&["list"]).stdout);
}

#[test]
fn copied_sessions_share_one_pause_and_resume_together() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path();
    let backend = root.join("gallery-dl");
    script(
        &backend,
        "echo invoked >> calls\necho 'HTTP Error 429' >&2\nexit 1",
    );
    for file in ["first", "second"] {
        std::fs::write(
            root.join(file),
            "#HttpOnly_.instagram.com\tTRUE\t/\tTRUE\t0\tsessionid\tsynthetic\n",
        )
        .expect("cookies");
    }
    let run = |file: &str| {
        cli(root, "https://www.instagram.com/example/")
            .env("SCRAPMF_GALLERY_DL", &backend)
            .arg("--cookies")
            .arg(root.join(file))
            .output()
            .expect("run")
    };
    assert!(!run("first").status.success());
    let second = run("second");
    assert!(String::from_utf8_lossy(&second.stdout).contains("session paused"));
    let safety = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_scrapmf"))
            .env("XDG_CONFIG_HOME", root.join("config"))
            .arg("safety")
            .args(args)
            .output()
            .expect("safety")
    };
    let list = safety(&["list"]);
    let rows = String::from_utf8_lossy(&list.stdout);
    assert_eq!(rows.lines().count(), 1);
    assert!(
        safety(&["resume", rows.split_whitespace().next().expect("id")])
            .status
            .success()
    );
    script(&backend, "echo invoked >> calls");
    assert!(run("second").status.success());
    assert_eq!(
        std::fs::read_to_string(root.join("calls"))
            .expect("log")
            .lines()
            .count(),
        2
    );
}

#[test]
fn execution_and_preview_use_the_actual_host() {
    for url in [
        "https://example.invalid/?site=tiktok.com",
        "https://tiktok.com.example.invalid/person",
        "https://example.invalid/threads.net/person",
        "https://threads.com.example.invalid/person",
    ] {
        for dry_run in [true, false] {
            let root = tempfile::tempdir().expect("tempdir");
            let backend = root.path().join("gallery-dl");
            std::fs::write(
                &backend,
                "#!/bin/sh\nprintf invoked > \"$SCRAPMF_TEST_INVOKED\"\n",
            )
            .expect("backend");
            std::fs::set_permissions(&backend, std::fs::Permissions::from_mode(0o700))
                .expect("chmod");
            assert_eq!(
                scrapmf::application::scraper::provider_for_url(url).name(),
                "gallery-dl"
            );
            let mut command = cli(root.path(), url);
            command
                .env("SCRAPMF_GALLERY_DL", backend)
                .env("SCRAPMF_TEST_INVOKED", root.path().join("invoked"));
            if dry_run {
                command.arg("--dry-run");
            }
            let output = command.output().expect("CLI");
            assert!(
                output.status.success(),
                "{url}, dry_run={dry_run}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(root.path().join("invoked").exists());
        }
    }
}

#[test]
fn plugins_without_safe_retry_controls_are_refused_before_any_network_request() {
    for (id, executable, url) in [
        ("tiktok", "tikstractormf", "https://www.tiktok.com/@person"),
        (
            "threads",
            "threadstractormf",
            "https://www.threads.net/@person",
        ),
    ] {
        for dry_run in [true, false] {
            let root = tempfile::tempdir().expect("tempdir");
            let managed = root.path().join("data/scrapmf/bin");
            let plugin_dir = root.path().join(format!("data/scrapmf/plugins/{id}"));
            let venv_bin = plugin_dir.join("venv/bin").join(executable);
            script(&venv_bin, "exit 0");
            std::fs::write(plugin_dir.join("version"), "test\n").expect("version marker");
            script(
                &managed.join(executable),
                r#"if [ "$1" = "--help" ]; then printf 'no safe retry switch\n'; exit 0; fi
printf 'called\n' >> "$SCRAPMF_TEST_PLUGIN_CALLS"
exit 0"#,
            );
            script(&managed.join("gallery-dl.bin"), "exit 0");
            let system_bin = root.path().join("system-bin");
            script(
                &system_bin.join("gallery-dl"),
                r#"printf invoked > "$SCRAPMF_TEST_GALLERY_CALLS""#,
            );
            let mut paths = vec![system_bin];
            paths.extend(std::env::split_paths(
                &std::env::var_os("PATH").unwrap_or_default(),
            ));
            let mut command = cli(root.path(), url);
            command
                .env("PATH", std::env::join_paths(paths).expect("PATH"))
                .env(
                    "SCRAPMF_TEST_PLUGIN_CALLS",
                    root.path().join("plugin-calls"),
                )
                .env(
                    "SCRAPMF_TEST_GALLERY_CALLS",
                    root.path().join("gallery-calls"),
                );
            if dry_run {
                command.arg("--dry-run");
            }
            let output = command.output().expect("CLI");
            assert!(
                !output.status.success(),
                "{id} failure must remain a failure"
            );
            assert!(
                !root.path().join("plugin-calls").exists(),
                "{id}, dry_run={dry_run}: plugin must not be launched"
            );
            assert!(!root.path().join("gallery-calls").exists());
            assert!(
                String::from_utf8_lossy(&output.stdout).contains("does not support"),
                "{id}, dry_run={dry_run}: {}",
                String::from_utf8_lossy(&output.stdout)
            );
        }
    }
}

#[test]
fn compatible_plugins_receive_the_mandatory_stop_flag() {
    for (id, executable, url) in [
        ("tiktok", "tikstractormf", "https://www.tiktok.com/@person"),
        (
            "threads",
            "threadstractormf",
            "https://www.threads.net/@person",
        ),
    ] {
        let root = tempfile::tempdir().expect("tempdir");
        let managed = root.path().join("data/scrapmf/bin");
        let plugin_dir = root.path().join(format!("data/scrapmf/plugins/{id}"));
        script(&plugin_dir.join("venv/bin").join(executable), "exit 0");
        std::fs::write(plugin_dir.join("version"), "test\n").expect("marker");
        script(
            &managed.join(executable),
            r#"if [ "$1" = "--help" ]; then printf '%s\n' '--stop-on-restriction'; exit 0; fi
printf '%s\n' "$@" > "$SCRAPMF_TEST_PLUGIN_ARGS"
printf 'HTTP Error 429: Too Many Requests\n' >&2"#,
        );
        let args_file = root.path().join("args");
        let output = cli(root.path(), url)
            .env("SCRAPMF_TEST_PLUGIN_ARGS", &args_file)
            .output()
            .expect("CLI");
        assert!(!output.status.success());
        let args = std::fs::read_to_string(args_file).expect("plugin arguments");
        assert!(args.contains("--stop-on-restriction"), "{id}: {args}");
        let listing = Command::new(env!("CARGO_BIN_EXE_scrapmf"))
            .args(["safety", "list"])
            .env("XDG_CONFIG_HOME", root.path().join("config"))
            .output()
            .expect("safety list");
        assert!(listing.status.success());
        assert!(
            String::from_utf8_lossy(&listing.stdout).contains(id),
            "{id}: restriction must be persisted"
        );
    }
}

#[test]
fn managed_gallery_dl_403_never_retries_with_system_gallery_dl() {
    for dry_run in [true, false] {
        let root = tempfile::tempdir().expect("tempdir");
        script(
            &root.path().join("data/scrapmf/bin/gallery-dl.bin"),
            "printf '403 Forbidden\\n' >&2\nexit 1",
        );
        let system_bin = root.path().join("system-bin");
        script(
            &system_bin.join("gallery-dl"),
            r#"printf invoked > "$SCRAPMF_TEST_GALLERY_CALLS""#,
        );
        let mut paths = vec![system_bin];
        paths.extend(std::env::split_paths(
            &std::env::var_os("PATH").unwrap_or_default(),
        ));
        let mut command = cli(root.path(), "https://example.invalid/gallery");
        command
            .env("PATH", std::env::join_paths(paths).expect("PATH"))
            .env(
                "SCRAPMF_TEST_GALLERY_CALLS",
                root.path().join("gallery-calls"),
            );
        if dry_run {
            command.arg("--dry-run");
        }
        let output = command.output().expect("CLI");
        assert!(
            !output.status.success(),
            "403 must remain a failure: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(!root.path().join("gallery-calls").exists());
    }
}

#[test]
fn rate_limit_never_retries_even_when_backend_exits_successfully() {
    for dry_run in [true, false] {
        let root = tempfile::tempdir().expect("tempdir");
        let backend = root.path().join("gallery-dl");
        script(
            &backend,
            r#"printf 'called\n' >> "$SCRAPMF_TEST_CALLS"
printf 'HTTP Error 429: Too Many Requests\n' >&2
for i in $(seq 1 45); do printf 'other warning %s\n' "$i" >&2; done
exit 0"#,
        );
        let mut command = cli(root.path(), "https://www.instagram.com/person/");
        command
            .env("SCRAPMF_GALLERY_DL", backend)
            .env("SCRAPMF_TEST_CALLS", root.path().join("calls"));
        if dry_run {
            command.arg("--dry-run");
        }
        let output = command.output().expect("CLI");
        assert!(
            !output.status.success(),
            "429 must not count as success even if backend exits 0"
        );
        let report: serde_json::Value =
            serde_json::from_slice(&output.stdout).expect("JSON report");
        assert_eq!(report["status"], "failed");
        assert!(
            report["failed"].to_string().contains("429"),
            "original restriction must survive 40 later log lines: {report}"
        );
        assert_eq!(
            std::fs::read_to_string(root.path().join("calls")).expect("backend called"),
            "called\n",
            "dry_run={dry_run}: backend must run exactly once"
        );
    }
}

#[test]
fn restricted_sub_url_stops_before_the_next_content_kind() {
    for warning in [
        "HTTP Error 429: Too Many Requests",
        "403 Forbidden",
        "challenge_required",
    ] {
        let root = tempfile::tempdir().expect("tempdir");
        let backend = root.path().join("gallery-dl");
        script(
            &backend,
            r#"printf 'called\n' >> "$SCRAPMF_TEST_CALLS"
printf '%s\n' "$SCRAPMF_TEST_WARNING" >&2
exit 0"#,
        );
        let output = Command::new(std::env::current_exe().expect("test executable"))
            .args(["--exact", "restricted_sub_url_child", "--nocapture"])
            .current_dir(root.path())
            .env("HOME", root.path())
            .env("XDG_CONFIG_HOME", root.path().join("config"))
            .env("XDG_DATA_HOME", root.path().join("data"))
            .env("SCRAPMF_GALLERY_DL", backend)
            .env("SCRAPMF_TEST_WARNING", warning)
            .env("SCRAPMF_TEST_RESTRICTION_CHILD", "1")
            .env("SCRAPMF_TEST_CALLS", root.path().join("calls"))
            .output()
            .expect("child");
        assert!(
            output.status.success(),
            "child failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            std::fs::read_to_string(root.path().join("calls")).expect("backend called"),
            "called\n",
            "{warning}: no other content kind should run"
        );
    }
}

#[test]
fn restricted_sub_url_child() {
    if std::env::var_os("SCRAPMF_TEST_RESTRICTION_CHILD").is_none() {
        return;
    }
    let req = scrapmf::application::scraper::ScrapeRequest {
        url: "https://www.instagram.com/person/".into(),
        extra_urls: vec!["https://www.instagram.com/person/reels/".into()],
        no_archive: true,
        output: Some(std::env::current_dir().expect("cwd").join("media")),
        ..Default::default()
    };
    let outcome = scrapmf::application::scraper::scrape(&req, false);
    match outcome {
        Ok(outcome) => {
            assert_eq!(outcome.success_count, 0);
            assert_eq!(outcome.failed.len(), 1);
        }
        Err(error) => {
            let failure = error
                .downcast_ref::<scrapmf::application::scraper::ScrapeFailure>()
                .expect("failed scrape carries outcome");
            assert_eq!(failure.outcome.failed.len(), 1);
        }
    }
}

#[test]
fn a_site_restriction_persists_until_explicit_resume() {
    let root = tempfile::tempdir().expect("tempdir");
    let backend = root.path().join("gallery-dl");
    script(
        &backend,
        r#"printf 'called\n' >> "$SCRAPMF_TEST_CALLS"
if [ "$SCRAPMF_TEST_WARNING" = "1" ]; then
  printf 'HTTP Error 429: Too Many Requests\n' >&2
fi"#,
    );
    let calls = root.path().join("calls");
    let url = "https://www.instagram.com/person/";
    let first = cli(root.path(), url)
        .env("SCRAPMF_GALLERY_DL", &backend)
        .env("SCRAPMF_TEST_CALLS", &calls)
        .env("SCRAPMF_TEST_WARNING", "1")
        .output()
        .expect("first scrape");
    assert!(!first.status.success());
    let second = cli(root.path(), url)
        .env("SCRAPMF_GALLERY_DL", &backend)
        .env("SCRAPMF_TEST_CALLS", &calls)
        .output()
        .expect("second scrape");
    assert!(!second.status.success());
    assert!(
        String::from_utf8_lossy(&second.stdout).contains("session paused"),
        "paused diagnostic: {}",
        String::from_utf8_lossy(&second.stdout)
    );
    assert_eq!(std::fs::read_to_string(&calls).expect("calls"), "called\n");

    let list = Command::new(env!("CARGO_BIN_EXE_scrapmf"))
        .args(["safety", "list"])
        .env("XDG_CONFIG_HOME", root.path().join("config"))
        .output()
        .expect("list");
    assert!(list.status.success());
    let listing = String::from_utf8_lossy(&list.stdout);
    let id = listing.split_whitespace().next().expect("session ID");
    assert_eq!(id.len(), 64);
    assert!(listing.contains("instagram"));
    assert!(!listing.contains("cookies"));

    let resume = Command::new(env!("CARGO_BIN_EXE_scrapmf"))
        .args(["safety", "resume", id])
        .env("XDG_CONFIG_HOME", root.path().join("config"))
        .output()
        .expect("resume");
    assert!(
        resume.status.success(),
        "{}",
        String::from_utf8_lossy(&resume.stderr)
    );
    let third = cli(root.path(), url)
        .env("SCRAPMF_GALLERY_DL", &backend)
        .env("SCRAPMF_TEST_CALLS", &calls)
        .output()
        .expect("resumed scrape");
    assert!(third.status.success());
    assert_eq!(
        std::fs::read_to_string(&calls).expect("calls"),
        "called\ncalled\n"
    );
}

#[test]
fn restriction_terminates_the_backend_before_it_can_continue() {
    let root = tempfile::tempdir().expect("tempdir");
    let backend = root.path().join("gallery-dl");
    script(
        &backend,
        r#"printf 'HTTP Error 429: Too Many Requests\n' >&2
sleep 3
printf later > "$SCRAPMF_TEST_LATER""#,
    );
    let started = std::time::Instant::now();
    let output = cli(root.path(), "https://www.instagram.com/person/")
        .env("SCRAPMF_GALLERY_DL", backend)
        .env("SCRAPMF_TEST_LATER", root.path().join("later"))
        .output()
        .expect("scrape");
    assert!(!output.status.success());
    assert!(
        started.elapsed() < std::time::Duration::from_secs(2),
        "backend continued running after reporting a restriction"
    );
    assert!(!root.path().join("later").exists());
}

#[test]
fn two_cli_processes_cannot_use_the_same_site_session_simultaneously() {
    let root = tempfile::tempdir().expect("tempdir");
    let backend = root.path().join("gallery-dl");
    script(
        &backend,
        r#"printf 'called\n' >> "$SCRAPMF_TEST_CALLS"
printf running > "$SCRAPMF_TEST_RUNNING"
sleep 2"#,
    );
    let calls = root.path().join("calls");
    let running = root.path().join("running");
    let mut first = cli(root.path(), "https://www.instagram.com/person/")
        .env("SCRAPMF_GALLERY_DL", &backend)
        .env("SCRAPMF_TEST_CALLS", &calls)
        .env("SCRAPMF_TEST_RUNNING", &running)
        .spawn()
        .expect("first process");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while !running.exists() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(running.exists(), "first process did not start");
    let second = cli(root.path(), "https://www.instagram.com/person/")
        .env("SCRAPMF_GALLERY_DL", &backend)
        .env("SCRAPMF_TEST_CALLS", &calls)
        .env("SCRAPMF_TEST_RUNNING", &running)
        .output()
        .expect("second process");
    assert!(!second.status.success());
    assert!(String::from_utf8_lossy(&second.stdout).contains("already in use"));
    assert_eq!(std::fs::read_to_string(&calls).expect("calls"), "called\n");
    assert!(first.wait().expect("first process").success());
}

#[test]
fn native_browser_snapshot_shares_account_pause_with_independent_export() {
    let tmp = tempfile::tempdir().expect("temp");
    let root = tmp.path();
    let profile = root.join("config/mozilla/firefox/synthetic");
    std::fs::create_dir_all(&profile).expect("profile");
    let db = rusqlite::Connection::open(profile.join("cookies.sqlite")).expect("database");
    db.execute_batch(
        "CREATE TABLE moz_cookies (host TEXT,name TEXT,value TEXT,path TEXT,
        expiry INTEGER,isSecure INTEGER,isHttpOnly INTEGER);
        INSERT INTO moz_cookies VALUES ('.instagram.com','ds_user_id','987654321','/',0,1,1);",
    )
    .expect("fixture");
    let backend = root.join("gallery-dl");
    script(
        &backend,
        "echo called >> calls\necho 'HTTP redirect to challenge page' >&2",
    );
    let url = "https://www.instagram.com/example/";
    let first = cli(root, url)
        .args(["--cookies-from-browser", "firefox"])
        .env("SCRAPMF_GALLERY_DL", &backend)
        .output()
        .expect("browser");
    assert!(
        String::from_utf8_lossy(&first.stdout).contains("challenge page"),
        "{first:?}"
    );
    let export = root.join("export.txt");
    std::fs::write(
        &export,
        ".instagram.com\tTRUE\t/\tTRUE\t0\tsessionid\t987654321%3Aother\n",
    )
    .expect("export");
    let second = cli(root, url)
        .arg("--cookies")
        .arg(export)
        .env("SCRAPMF_GALLERY_DL", &backend)
        .output()
        .expect("export run");
    assert!(
        String::from_utf8_lossy(&second.stdout).contains("session paused"),
        "{second:?}"
    );
    assert_eq!(
        std::fs::read_to_string(root.join("calls")).expect("calls"),
        "called\n"
    );
}

#[test]
fn browser_decryption_failure_never_selects_a_cached_cookie_profile() {
    let root = tempfile::tempdir().expect("tempdir");
    let cookies_dir = root.path().join("config/scrapmf/cookies");
    std::fs::create_dir_all(&cookies_dir).expect("cookies");
    let name = scrapmf::config::cookies::auto_profile_name("firefox");
    std::fs::write(
        cookies_dir.join(format!("{name}.txt")),
        "# Netscape HTTP Cookie File\n.instagram.com\tTRUE\t/\tTRUE\t0\tsessionid\tsynthetic\n",
    )
    .expect("cached profile");
    let backend = root.path().join("gallery-dl");
    script(
        &backend,
        r#"printf 'called\n' >> "$SCRAPMF_TEST_CALLS"
for arg in "$@"; do
    if [ "$arg" = "--cookies" ]; then
        printf changed > "$SCRAPMF_TEST_CHANGED_IDENTITY"
        exit 0
    fi
done
printf 'Failed to decrypt cookie (DPAPI)\n' >&2
exit 1"#,
    );
    let output = cli(root.path(), "https://www.instagram.com/person/")
        .args(["--cookies-from-browser", "firefox"])
        .env("SCRAPMF_GALLERY_DL", backend)
        .env("SCRAPMF_TEST_CALLS", root.path().join("calls"))
        .env("SCRAPMF_TEST_CHANGED_IDENTITY", root.path().join("changed"))
        .output()
        .expect("CLI");
    assert!(
        !output.status.success(),
        "invalid explicit session must fail"
    );
    assert!(!root.path().join("changed").exists());
    assert!(
        !root.path().join("calls").exists(),
        "failed capture must stop before the backend"
    );
}

#[test]
fn malformed_mp4_reported_by_a_backend_does_not_abort_the_cli() {
    let root = tempfile::tempdir().expect("tempdir");
    let media = root.path().join("overflow.mp4");
    let bytes = [
        8u32.to_be_bytes().as_slice(),
        b"ftyp",
        &1u32.to_be_bytes(),
        b"moov",
        &u64::MAX.to_be_bytes(),
    ]
    .concat();
    std::fs::write(&media, bytes).expect("malformed media");
    let backend = root.path().join("gallery-dl");
    script(&backend, r#"printf '%s\n' "$SCRAPMF_TEST_MEDIA""#);
    let output = cli(root.path(), "https://example.invalid/gallery")
        .env("SCRAPMF_GALLERY_DL", backend)
        .env("SCRAPMF_TEST_MEDIA", media)
        .output()
        .expect("CLI");
    assert!(
        output.status.success(),
        "media inspection must not abort the process: {:?}\n{}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
}
