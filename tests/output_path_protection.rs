#![allow(clippy::expect_used, clippy::unwrap_used, clippy::expect_fun_call)]
mod common;

use common::{scrapmf_bin, temp_xdg};
use std::process::Command;

#[test]
fn rejects_protected_root() {
    let xdg = temp_xdg();
    let out = Command::new(scrapmf_bin())
        .args(["scrape", "https://example.com/gallery", "-o", "/etc/foo"])
        .env("XDG_CONFIG_HOME", xdg.path())
        .env("SCRAPMF_NO_INIT", "1")
        .output()
        .expect("run");
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let combined = format!("{stdout}{stderr}");
    assert!(
        combined.contains("protected") || combined.contains("protegido"),
        "expected protected path error, got: {combined}"
    );
}

#[test]
fn rejects_parent_traversal() {
    let xdg = temp_xdg();
    let out = Command::new(scrapmf_bin())
        .args(["scrape", "https://example.com/gallery", "-o", "../out"])
        .env("XDG_CONFIG_HOME", xdg.path())
        .env("SCRAPMF_NO_INIT", "1")
        .output()
        .expect("run");
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let combined = format!("{stdout}{stderr}");
    assert!(
        combined.contains("..")
            || combined.contains("traversal")
            || combined.contains("not allowed"),
        "expected traversal error, got: {combined}"
    );
}

#[test]
fn rejects_root() {
    let xdg = temp_xdg();
    let out = Command::new(scrapmf_bin())
        .args(["scrape", "https://example.com/gallery", "-o", "/"])
        .env("XDG_CONFIG_HOME", xdg.path())
        .env("SCRAPMF_NO_INIT", "1")
        .output()
        .expect("run");
    assert!(!out.status.success());
}
