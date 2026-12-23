#![cfg(target_os = "linux")]
#![allow(clippy::expect_used)]

use std::os::unix::fs::PermissionsExt;
use std::process::Command;

#[test]
fn facebook_restriction_stops_candidates_and_persists_pause() {
    let root = tempfile::tempdir().expect("tempdir");
    let backend = root.path().join("gallery-dl");
    std::fs::write(
        &backend,
        "#!/bin/sh\nprintf 'called\\n' >> \"$SCRAPMF_TEST_CALLS\"\nprintf 'HTTP Error 429: Too Many Requests\\n' >&2\nprintf 'username\\npretend_success\\n'\n",
    )
    .expect("script");
    std::fs::set_permissions(&backend, std::fs::Permissions::from_mode(0o700)).expect("chmod");
    let calls = root.path().join("calls");
    for _ in 0..2 {
        let out = Command::new(std::env::current_exe().expect("test executable"))
            .args(["--exact", "facebook_child", "--nocapture"])
            .env("HOME", root.path())
            .env("XDG_CONFIG_HOME", root.path().join("config"))
            .env("XDG_DATA_HOME", root.path().join("data"))
            .env("SCRAPMF_GALLERY_DL", &backend)
            .env("SCRAPMF_TEST_CALLS", &calls)
            .env("SCRAPMF_TEST_FACEBOOK_CHILD", "1")
            .output()
            .expect("resolver child");
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    assert_eq!(std::fs::read_to_string(calls).expect("calls"), "called\n");
}

#[test]
fn facebook_child() {
    if std::env::var_os("SCRAPMF_TEST_FACEBOOK_CHILD").is_none() {
        return;
    }
    let result = scrapmf::application::facebook_resolver::resolve_facebook_id_to_username(
        "123456789012345",
        None,
        None,
    );
    assert!(
        result.is_err(),
        "restricted response must not resolve username"
    );
}

#[test]
fn facebook_curl_fallback_stops_on_first_http_restriction() {
    let root = tempfile::tempdir().expect("tempdir");
    let bin = root.path().join("bin");
    std::fs::create_dir_all(&bin).expect("bin");
    let gallery = bin.join("gallery-dl");
    let curl = bin.join("curl");
    std::fs::write(&gallery, "#!/bin/sh\nexit 1\n").expect("gallery script");
    std::fs::write(
        &curl,
        "#!/bin/sh\nprintf 'called\\n' >> \"$SCRAPMF_TEST_CURL_CALLS\"\nprintf '{\"username\":\"pretend_success\"}\\nSCRAPMF_HTTP_STATUS:403'\n",
    )
    .expect("curl script");
    for script in [&gallery, &curl] {
        std::fs::set_permissions(script, std::fs::Permissions::from_mode(0o700)).expect("chmod");
    }
    let mut paths = vec![bin];
    paths.extend(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    ));
    let calls = root.path().join("curl-calls");
    for _ in 0..2 {
        let out = Command::new(std::env::current_exe().expect("test executable"))
            .args(["--exact", "facebook_curl_child", "--nocapture"])
            .env("HOME", root.path())
            .env("XDG_CONFIG_HOME", root.path().join("config"))
            .env("XDG_DATA_HOME", root.path().join("data"))
            .env("PATH", std::env::join_paths(&paths).expect("PATH"))
            .env("SCRAPMF_GALLERY_DL", &gallery)
            .env("SCRAPMF_TEST_CURL_CALLS", &calls)
            .env("SCRAPMF_TEST_FB_CURL_CHILD", "1")
            .output()
            .expect("resolver child");
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    assert_eq!(std::fs::read_to_string(calls).expect("calls"), "called\n");
}

#[test]
fn facebook_curl_child() {
    if std::env::var_os("SCRAPMF_TEST_FB_CURL_CHILD").is_none() {
        return;
    }
    let result = scrapmf::application::facebook_resolver::resolve_facebook_id_to_username(
        "123456789012345",
        None,
        None,
    );
    assert!(result.is_err(), "curl 403 must not return a username");
}
