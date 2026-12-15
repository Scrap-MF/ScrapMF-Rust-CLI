#![cfg(target_os = "linux")]
#![allow(clippy::expect_used)]

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output};

fn command(root: &Path, args: &[&str]) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_scrapmf"));
    cmd.args(args)
        .current_dir(root)
        .env("HOME", root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_DATA_HOME", root.join("data"))
        .env("XDG_STATE_HOME", root.join("state"))
        .env("TMPDIR", root)
        .env("SCRAPMF_NO_INIT", "1")
        .env("SCRAPMF_GALLERY_DL", root.join("gallery-dl"));
    cmd
}

fn backend(root: &Path, body: &str) {
    let path = root.join("gallery-dl");
    std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).expect("backend");
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).expect("chmod");
}

fn document(output: &Output) -> serde_json::Value {
    serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "stdout must be exactly one JSON document: {error}\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    })
}

#[test]
fn validation_and_backend_errors_emit_the_same_json_shape_as_success() {
    let root = tempfile::tempdir().expect("tempdir");
    backend(root.path(), "exit 0");
    for (url, exit) in [
        ("https://example.invalid/gallery", 0),
        ("file:///secret", 1),
    ] {
        let output = command(root.path(), &["scrape", url, "--dry-run", "--json"])
            .output()
            .expect("CLI");
        assert_eq!(output.status.code(), Some(exit));
        let doc = document(&output);
        for key in [
            "schema_version",
            "status",
            "exit_code",
            "success_count",
            "failed",
            "skipped",
            "challenge_failures",
            "files",
            "integrity",
            "diagnostics",
            "error",
        ] {
            assert!(doc.get(key).is_some(), "missing {key}: {doc}");
        }
        assert_eq!(doc["status"], if exit == 0 { "success" } else { "failed" });
        assert_eq!(doc["exit_code"], exit);
    }
    backend(
        root.path(),
        "printf 'synthetic backend failure\\n' >&2\nexit 3",
    );
    let output = command(
        root.path(),
        &["scrape", "https://example.invalid/gallery", "--json"],
    )
    .output()
    .expect("CLI");
    assert_eq!(output.status.code(), Some(1));
    let doc = document(&output);
    assert_eq!(doc["status"], "failed");
    assert_eq!(doc["failed"].as_array().expect("failed").len(), 1);
}

#[test]
fn completed_files_are_reported_even_when_the_backend_later_fails() {
    let root = tempfile::tempdir().expect("tempdir");
    let media = root.path().join("photo.jpg");
    std::fs::write(&media, b"synthetic media").expect("media");
    backend(
        root.path(),
        "printf '%s\\n' \"$SCRAPMF_TEST_MEDIA\"\nexit 3",
    );
    let output = command(
        root.path(),
        &["scrape", "https://example.invalid/gallery", "--json"],
    )
    .env("SCRAPMF_TEST_MEDIA", &media)
    .output()
    .expect("CLI");
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        document(&output)["files"][0],
        media.to_string_lossy().as_ref()
    );
}

#[test]
fn integrity_failures_emit_partial_json_and_a_nonzero_exit() {
    for (name, content, issue) in [
        ("empty.jpg", b"".as_slice(), "empty"),
        ("truncated.mp4", b"not an MP4".as_slice(), "missing_moov"),
        ("unfinished.part", b"incomplete".as_slice(), "partial_file"),
    ] {
        let root = tempfile::tempdir().expect("tempdir");
        let media = root.path().join(name);
        std::fs::write(&media, content).expect("media");
        backend(root.path(), "printf '%s\\n' \"$SCRAPMF_TEST_MEDIA\"");
        let output = command(
            root.path(),
            &["scrape", "https://example.invalid/gallery", "--json"],
        )
        .env("SCRAPMF_TEST_MEDIA", &media)
        .output()
        .expect("CLI");
        assert_eq!(output.status.code(), Some(1), "{name}");
        let doc = document(&output);
        assert_eq!(doc["status"], "partial");
        assert_eq!(doc["integrity"]["issues"][0]["kind"], issue);
    }
}

#[test]
fn json_is_rejected_for_commands_without_a_machine_output_contract() {
    let root = tempfile::tempdir().expect("tempdir");
    for args in [
        vec!["config", "path", "--json"],
        vec!["sites", "--json"],
        vec!["profiles", "--json"],
        vec!["plugins", "list", "--json"],
        vec!["setup", "--json"],
        vec!["--json"],
    ] {
        let output = command(root.path(), &args).output().expect("CLI");
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(output.stdout.is_empty(), "{args:?}");
        assert!(
            !root.path().join("config").exists(),
            "reject before startup"
        );
    }
}

#[test]
fn json_cancellation_emits_a_document_and_returns_130() {
    let root = tempfile::tempdir().expect("tempdir");
    let path = root.path().join("gallery-dl");
    std::fs::write(&path,
        "#!/usr/bin/env python3\nimport os, signal\nfrom pathlib import Path\nPath('ready').write_text(str(os.getpid()))\nsignal.pause()\n"
    ).expect("backend");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).expect("chmod");
    let driver = r#"
import os, signal, subprocess, sys, time
p = subprocess.Popen([sys.argv[1], 'scrape', 'https://example.invalid/gallery', '--json'],
                     stdout=subprocess.PIPE, stderr=subprocess.PIPE)
backend = None
try:
    deadline = time.monotonic() + 5
    while not os.path.exists('ready'):
        assert p.poll() is None, 'CLI exited before backend'
        assert time.monotonic() < deadline, 'readiness timeout'
        time.sleep(0.01)
    backend = int(open('ready').read())
    p.send_signal(signal.SIGINT)
    out, err = p.communicate(timeout=5)
    assert p.returncode == 130, (p.returncode, err)
    sys.stdout.buffer.write(out)
finally:
    if p.poll() is None:
        p.kill()
    p.wait()
    if backend is not None:
        try: os.killpg(backend, signal.SIGKILL)
        except ProcessLookupError: pass
"#;
    let env = command(root.path(), &[]);
    let output = Command::new("python3")
        .args(["-c", driver, env!("CARGO_BIN_EXE_scrapmf")])
        .current_dir(root.path())
        .envs(
            env.get_envs()
                .filter_map(|(key, value)| value.map(|v| (key, v))),
        )
        .output()
        .expect("supervisor");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let doc = document(&output);
    assert_eq!(doc["status"], "cancelled");
    assert_eq!(doc["exit_code"], 130);
}

#[test]
fn exhausted_challenges_produce_a_partial_report() {
    let root = tempfile::tempdir().expect("tempdir");
    backend(
        root.path(),
        "printf 'Failed to retrieve rehydration data (3/3)\\n' >&2",
    );
    let output = command(
        root.path(),
        &["scrape", "https://example.invalid/gallery", "--json"],
    )
    .output()
    .expect("CLI");
    assert_eq!(output.status.code(), Some(1));
    let doc = document(&output);
    assert_eq!(doc["status"], "partial");
    assert_eq!(doc["challenge_failures"], 1);
}

#[test]
fn hevc_compatibility_warning_does_not_make_a_complete_run_fail() {
    fn atom(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        [&((body.len() + 8) as u32).to_be_bytes()[..], kind, body].concat()
    }
    let root = tempfile::tempdir().expect("tempdir");
    let stsd = atom(b"stsd", &[&[0; 12][..], b"hvc1"].concat());
    let mdia = atom(b"mdia", &atom(b"minf", &atom(b"stbl", &stsd)));
    let trak = atom(b"trak", &[atom(b"tkhd", &[0; 8]), mdia].concat());
    let media = root.path().join("video.mp4");
    std::fs::write(&media, atom(b"moov", &trak)).expect("HEVC fixture");
    backend(root.path(), "printf '%s\\n' \"$SCRAPMF_TEST_MEDIA\"");
    let output = command(
        root.path(),
        &["scrape", "https://example.invalid/gallery", "--json"],
    )
    .env("SCRAPMF_TEST_MEDIA", media)
    .output()
    .expect("CLI");
    assert_eq!(output.status.code(), Some(0));
    let doc = document(&output);
    assert_eq!(doc["status"], "success");
    assert_eq!(doc["integrity"]["issues"][0]["kind"], "hevc_codec");
    assert_eq!(doc["integrity"]["issues"][0]["remedy"], "leave_it");
}

#[test]
fn optional_media_scanner_cannot_contaminate_json_stdout() {
    let root = tempfile::tempdir().expect("tempdir");
    backend(root.path(), "exit 0");
    let config = root.path().join("config/scrapmf");
    std::fs::create_dir_all(&config).expect("config directory");
    std::fs::write(
        config.join("config.toml"),
        "[plugins]\ntermux_scan_disabled = false\n",
    )
    .expect("enabled scanner");
    let scanner = root.path().join("scan");
    std::fs::write(
        &scanner,
        "#!/bin/sh\nprintf 'scanner progress\\n'\nprintf invoked > scanner-invoked\n",
    )
    .expect("scanner");
    std::fs::set_permissions(&scanner, std::fs::Permissions::from_mode(0o700)).expect("chmod");
    let output = command(
        root.path(),
        &["scrape", "https://example.invalid/gallery", "--json"],
    )
    .env("SCRAPMF_TERMUX_SCAN_BIN", scanner)
    .output()
    .expect("CLI");
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(document(&output)["status"], "success");
    assert!(root.path().join("scanner-invoked").exists());
    assert!(String::from_utf8_lossy(&output.stderr).contains("scanner progress"));
}

#[test]
fn rejected_layers_are_in_json_even_with_non_utf8_filenames() {
    use std::os::unix::ffi::OsStringExt;
    let root = tempfile::tempdir().expect("tempdir");
    let sites = root.path().join("config/scrapmf/sites");
    std::fs::create_dir_all(&sites).expect("sites");
    std::fs::write(
        sites.join(std::ffi::OsString::from_vec(b"bad-\xff.toml".to_vec())),
        "site = 'example'",
    )
    .expect("fixture");
    let output = command(
        root.path(),
        &["scrape", "https://example.invalid/gallery", "--json"],
    )
    .output()
    .expect("CLI");
    assert_eq!(output.status.code(), Some(1));
    let doc = document(&output);
    assert_eq!(doc["status"], "failed");
    assert_eq!(doc["diagnostics"].as_array().expect("diagnostics").len(), 1);
}

#[test]
fn configuration_rejection_json_does_not_expose_source_contents() {
    let root = tempfile::tempdir().expect("tempdir");
    let sites = root.path().join("config/scrapmf/sites");
    std::fs::create_dir_all(&sites).expect("sites");
    std::fs::write(
        sites.join("private.toml"),
        "cookie_profile = 'synthetic-secret'\nrate_limit = 'invalid type'\n",
    )
    .expect("fixture");
    let output = command(
        root.path(),
        &["scrape", "https://example.invalid/gallery", "--json"],
    )
    .output()
    .expect("CLI");
    assert_eq!(output.status.code(), Some(1));
    let doc = document(&output);
    assert!(
        doc["diagnostics"][0]["path"]
            .as_str()
            .expect("path")
            .ends_with("private.toml")
    );
    assert!(!String::from_utf8_lossy(&output.stdout).contains("synthetic-secret"));
    assert!(!String::from_utf8_lossy(&output.stderr).contains("synthetic-secret"));
}

#[test]
fn json_stays_clean_during_real_startup_and_doctor_reports_its_exit_code() {
    let root = tempfile::tempdir().expect("tempdir");
    backend(root.path(), "printf 'synthetic output\\n'");
    let output = command(
        root.path(),
        &[
            "scrape",
            "https://example.invalid/gallery",
            "--json",
            "--dry-run",
        ],
    )
    .env_remove("SCRAPMF_NO_INIT")
    .output()
    .expect("CLI");
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(document(&output)["status"], "success");
    let output = command(root.path(), &["doctor", "--json"])
        .output()
        .expect("doctor");
    let doc = document(&output);
    assert_eq!(doc["schema_version"], 1);
    assert_eq!(doc["exit_code"], output.status.code().expect("exit code"));
    assert_eq!(doc["ok"], output.status.success());
}
