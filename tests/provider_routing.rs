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
fn plugin_403_never_retries_via_gallery_dl_or_repeats_the_plugin() {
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
                r#"printf 'called\n' >> "$SCRAPMF_TEST_PLUGIN_CALLS"
# Bound the old recursive retry so this regression fails without hanging.
if [ -f "$SCRAPMF_TEST_FIRST_CALL" ]; then exit 0; fi
printf called > "$SCRAPMF_TEST_FIRST_CALL"
printf '403 Forbidden\n' >&2
exit 1"#,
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
                .env("SCRAPMF_TEST_FIRST_CALL", root.path().join("first-call"))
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
            assert_eq!(
                std::fs::read_to_string(root.path().join("plugin-calls")).expect("plugin called"),
                "called\n",
                "{id}, dry_run={dry_run}: plugin must run only once"
            );
            assert!(!root.path().join("gallery-calls").exists());
        }
    }
}

#[test]
fn managed_gallery_dl_403_can_still_retry_with_system_gallery_dl() {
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
            output.status.success(),
            "gallery-dl fallback must remain usable: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(root.path().join("gallery-calls").exists());
    }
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
    assert_eq!(
        std::fs::read_to_string(root.path().join("calls")).expect("backend called"),
        "called\n"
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
