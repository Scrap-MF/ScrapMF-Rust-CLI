#![allow(clippy::expect_used, clippy::unwrap_used, clippy::expect_fun_call)]
mod common;

use common::{scrapmf_bin, temp_xdg};
use std::process::Command;

#[test]
fn rejects_missing_cookies_file() {
    let xdg = temp_xdg();
    let out = Command::new(scrapmf_bin())
        .args([
            "scrape",
            "https://example.com/gallery",
            "--cookies",
            "/nonexistent/cookies.txt",
        ])
        .env("XDG_CONFIG_HOME", xdg.path())
        .env("SCRAPMF_NO_INIT", "1")
        .output()
        .expect("run");
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let combined = format!("{stdout}{stderr}");
    assert!(
        combined.contains("not found") || combined.contains("no encontrado"),
        "expected not-found error, got: {combined}"
    );
}

#[test]
fn rejects_invalid_browser() {
    let xdg = temp_xdg();
    let out = Command::new(scrapmf_bin())
        .args([
            "scrape",
            "https://example.com/gallery",
            "--cookies-from-browser",
            "netscape",
        ])
        .env("XDG_CONFIG_HOME", xdg.path())
        .env("SCRAPMF_NO_INIT", "1")
        .output()
        .expect("run");
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let combined = format!("{stdout}{stderr}");
    assert!(
        combined.to_lowercase().contains("unsupported")
            || combined.to_lowercase().contains("browser"),
        "expected unsupported browser error, got: {combined}"
    );
}
