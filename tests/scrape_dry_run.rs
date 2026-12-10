#![allow(clippy::expect_used, clippy::unwrap_used, clippy::expect_fun_call)]
mod common;

use common::{fake_gallery_dl, scrapmf_bin, temp_xdg};
use std::process::Command;

#[test]
fn dry_run_with_fake_backend_succeeds() {
    let xdg = temp_xdg();
    let backend_dir = temp_xdg();
    let fake = fake_gallery_dl(
        backend_dir.path(),
        "echo \"https://example.com/file1.jpg\"\nexit 0",
    );

    let out = Command::new(scrapmf_bin())
        .args(["scrape", "https://example.com/gallery", "--dry-run"])
        .env("XDG_CONFIG_HOME", xdg.path())
        .env("SCRAPMF_NO_INIT", "1")
        .env("SCRAPMF_GALLERY_DL", &fake)
        .output()
        .expect("run");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success(),
        "expected success, got {:?}\nstdout: {stdout}\nstderr: {stderr}",
        out.status.code()
    );
}

#[test]
fn dry_run_json_emits_valid_json() {
    let xdg = temp_xdg();
    let backend_dir = temp_xdg();
    let fake = fake_gallery_dl(
        backend_dir.path(),
        "echo \"https://example.com/file1.jpg\"\nexit 0",
    );

    let out = Command::new(scrapmf_bin())
        .args([
            "scrape",
            "https://example.com/gallery",
            "--dry-run",
            "--json",
        ])
        .env("XDG_CONFIG_HOME", xdg.path())
        .env("SCRAPMF_NO_INIT", "1")
        .env("SCRAPMF_GALLERY_DL", &fake)
        .output()
        .expect("run");
    let stdout = String::from_utf8_lossy(&out.stdout);
    // Find a JSON object in stdout
    let trimmed = stdout.trim();
    // The last line should be JSON
    let last = trimmed.lines().last().unwrap_or("");
    let parsed: serde_json::Value =
        serde_json::from_str(last).expect(&format!("invalid JSON: {last}"));
    assert!(parsed.get("success_count").is_some());
    assert!(parsed.get("files").is_some());
}
