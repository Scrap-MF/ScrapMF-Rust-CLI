#![cfg(target_os = "linux")]
#![allow(clippy::expect_used)]

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

const COOKIES: &str =
    "# Netscape HTTP Cookie File\n.instagram.com\tTRUE\t/\tTRUE\t0\tsessionid\tsynthetic\n";

fn script(path: &Path, body: &str) {
    std::fs::write(path, format!("#!/bin/sh\n{body}\n")).expect("script");
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).expect("chmod");
}

fn firefox(root: &Path) {
    let profile = root.join("config/mozilla/firefox/synthetic");
    std::fs::create_dir_all(&profile).expect("profile");
    let db = rusqlite::Connection::open(profile.join("cookies.sqlite")).expect("database");
    db.execute_batch(
        "CREATE TABLE moz_cookies (
            host TEXT, name TEXT, value TEXT, path TEXT,
            expiry INTEGER, isSecure INTEGER, isHttpOnly INTEGER
        );
        INSERT INTO moz_cookies VALUES
            ('.instagram.com', 'sessionid', 'synthetic', '/', 0, 1, 1);",
    )
    .expect("synthetic cookies");
}

fn resolve(root: &Path, file: Option<&Path>, browser: Option<&str>, api_success: bool) -> bool {
    resolve_with_fallback(root, file, browser, api_success, false)
}

fn resolve_with_fallback(
    root: &Path,
    file: Option<&Path>,
    browser: Option<&str>,
    api_success: bool,
    gallery_success: bool,
) -> bool {
    resolve_with_status(root, file, browser, api_success, gallery_success, None)
}

fn resolve_with_status(
    root: &Path,
    file: Option<&Path>,
    browser: Option<&str>,
    api_success: bool,
    gallery_success: bool,
    status: Option<&str>,
) -> bool {
    let bin = root.join("bin");
    std::fs::create_dir_all(&bin).expect("bin");
    script(
        &bin.join("curl"),
        r#"printf 'called\n' >> "$SCRAPMF_TEST_CURL_CALLS"
printf '%s\n' "$@" > "$SCRAPMF_TEST_CURL_ARGS"
previous=
for arg in "$@"; do
    if [ "$previous" = "--cookie" ]; then
        stat -c '%a' "$arg" > "$SCRAPMF_TEST_COOKIE_MODE"
    fi
    previous=$arg
done
printf '%s\n' "$SCRAPMF_TEST_API_RESPONSE"
if [ -n "$SCRAPMF_TEST_API_STATUS" ]; then
    printf '%s' "$SCRAPMF_TEST_API_STATUS"
fi"#,
    );
    script(
        &bin.join("gallery-dl"),
        r#"printf '%s\n' "$@" > "$SCRAPMF_TEST_GALLERY_ARGS"
previous=
for arg in "$@"; do
    if [ "$previous" = "--cookies" ]; then
        test -r "$arg" || exit 1
    fi
    previous=$arg
done
if [ "$SCRAPMF_TEST_GALLERY_SUCCESS" = "true" ]; then
    printf 'username\nsynthetic_user\n'
else
    exit 1
fi"#,
    );
    let mut paths = vec![bin.clone()];
    paths.extend(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    ));
    let mut command = Command::new(std::env::current_exe().expect("test executable"));
    command
        .args(["--exact", "resolver_child", "--nocapture"])
        .current_dir(root)
        .env("HOME", root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_DATA_HOME", root.join("data"))
        .env("XDG_STATE_HOME", root.join("state"))
        .env("TMPDIR", root)
        .env("PATH", std::env::join_paths(paths).expect("PATH"))
        .env("SCRAPMF_GALLERY_DL", bin.join("gallery-dl"))
        .env("SCRAPMF_TEST_RESOLVER_CHILD", "1")
        .env("SCRAPMF_TEST_CURL_ARGS", root.join("curl-args"))
        .env("SCRAPMF_TEST_CURL_CALLS", root.join("curl-calls"))
        .env("SCRAPMF_TEST_COOKIE_MODE", root.join("cookie-mode"))
        .env("SCRAPMF_TEST_GALLERY_ARGS", root.join("gallery-args"))
        .env("SCRAPMF_TEST_GALLERY_SUCCESS", gallery_success.to_string())
        .env(
            "SCRAPMF_TEST_API_RESPONSE",
            if api_success {
                r#"{"user":{"username":"synthetic_user"}}"#
            } else {
                "{}"
            },
        )
        .env_remove("SCRAPMF_TEST_COOKIE_FILE")
        .env_remove("SCRAPMF_TEST_COOKIE_BROWSER");
    if let Some(status) = status {
        command.env("SCRAPMF_TEST_API_STATUS", status);
    } else {
        command.env_remove("SCRAPMF_TEST_API_STATUS");
    }
    if let Some(file) = file {
        command.env("SCRAPMF_TEST_COOKIE_FILE", file);
    }
    if let Some(browser) = browser {
        command.env("SCRAPMF_TEST_COOKIE_BROWSER", browser);
    }
    let output = command.output().expect("resolver subprocess");
    assert!(
        output.status.success(),
        "child failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    // A missing completion file must fail even if the harness ran zero tests.
    let result = std::fs::read_to_string(root.join("resolver-result")).expect("child completed");
    result == "ok"
}

#[test]
fn restricted_api_never_tries_a_second_host_or_gallery_dl() {
    for status in ["429", "403", "401"] {
        let root = tempfile::tempdir().expect("tempdir");
        assert!(!resolve_with_status(
            root.path(),
            None,
            None,
            false,
            true,
            Some(status),
        ));
        assert_eq!(
            std::fs::read_to_string(root.path().join("curl-calls")).expect("API called"),
            "called\n",
            "HTTP {status} must not trigger a second attempt"
        );
        assert!(!root.path().join("gallery-args").exists());
    }
}

#[test]
fn resolver_child() {
    if std::env::var_os("SCRAPMF_TEST_RESOLVER_CHILD").is_none() {
        return;
    }
    let file = std::env::var_os("SCRAPMF_TEST_COOKIE_FILE").map(std::path::PathBuf::from);
    let browser = std::env::var("SCRAPMF_TEST_COOKIE_BROWSER").ok();
    let result = scrapmf::application::instagram_resolver::resolve_instagram_username(
        "1234567890",
        file.as_deref(),
        browser.as_deref(),
    );
    std::fs::write(
        "resolver-result",
        if result.is_ok() { "ok" } else { "error" },
    )
    .expect("completion marker");
}

#[test]
fn borrowed_cookie_file_is_preserved_after_success_and_failure() {
    for api_success in [true, false] {
        let root = tempfile::tempdir().expect("tempdir");
        let path = root.path().join("__resolve_user_cookies.txt");
        std::fs::write(&path, COOKIES).expect("cookies");
        assert_eq!(
            resolve(root.path(), Some(&path), None, api_success),
            api_success
        );
        assert_eq!(
            std::fs::read_to_string(&path).expect("borrowed file must not be deleted"),
            COOKIES
        );
    }
}

#[test]
fn failed_chromium_capture_never_uses_available_firefox_session() {
    let root = tempfile::tempdir().expect("tempdir");
    firefox(root.path());
    assert!(!resolve(root.path(), None, Some("chrome"), true));
    assert!(!root.path().join("curl-args").exists());
}

#[test]
fn explicit_browser_profile_never_falls_back_to_default_firefox() {
    let root = tempfile::tempdir().expect("tempdir");
    firefox(root.path());
    assert!(!resolve(
        root.path(),
        None,
        Some("firefox:another-profile"),
        true
    ));
    assert!(!root.path().join("curl-args").exists());
}

#[test]
fn captured_cookie_files_are_private_and_removed_after_success_and_failure() {
    for api_success in [true, false] {
        let root = tempfile::tempdir().expect("tempdir");
        firefox(root.path());
        assert_eq!(
            resolve(root.path(), None, Some("firefox"), api_success),
            api_success
        );
        let args = std::fs::read_to_string(root.path().join("curl-args")).expect("curl invoked");
        let mut args = args.lines();
        let path = loop {
            let arg = args.next().expect("--cookie");
            if arg == "--cookie" {
                break args.next().expect("cookie path");
            }
        };
        assert!(
            !Path::new(path).exists(),
            "captured cookies must be removed"
        );
        assert_eq!(
            std::fs::read_to_string(root.path().join("cookie-mode"))
                .expect("cookie permissions")
                .trim(),
            "600"
        );
        let profiles = scrapmf_profiles(root.path());
        assert!(profiles.is_empty(), "no temporary profiles may remain");
    }
}

#[test]
fn api_failure_reuses_the_same_snapshot_for_gallery_dl() {
    let root = tempfile::tempdir().expect("tempdir");
    firefox(root.path());
    assert!(resolve_with_fallback(
        root.path(),
        None,
        Some("firefox"),
        false,
        true
    ));
    let curl = std::fs::read_to_string(root.path().join("curl-args")).expect("curl invoked");
    let gallery =
        std::fs::read_to_string(root.path().join("gallery-args")).expect("gallery invoked");
    let cookie_path = |args: &str, flag: &str| {
        let args: Vec<_> = args.lines().collect();
        let index = args
            .iter()
            .position(|arg| *arg == flag)
            .expect("cookie flag");
        args[index + 1].to_string()
    };
    assert!(!gallery.contains("--cookies-from-browser"));
    let path = cookie_path(&curl, "--cookie");
    assert_eq!(cookie_path(&gallery, "--cookies"), path);
    assert!(
        !Path::new(&path).exists(),
        "snapshot must be cleaned after fallback"
    );
    assert!(scrapmf_profiles(root.path()).is_empty());
}

fn scrapmf_profiles(root: &Path) -> Vec<std::path::PathBuf> {
    std::fs::read_dir(root.join("config/scrapmf/cookies"))
        .into_iter()
        .flatten()
        .map(|entry| entry.expect("entry").path())
        .collect()
}
