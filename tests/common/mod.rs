#![allow(clippy::expect_used, clippy::unwrap_used, clippy::expect_fun_call)]
//! Shared helpers for integration tests.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Absolute path to the compiled `scrapmf` binary.
pub fn scrapmf_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_scrapmf"))
}

/// Create an isolated XDG config dir (tempdir). Returns the TempDir (keep alive).
pub fn temp_xdg() -> tempfile::TempDir {
    tempfile::TempDir::new().expect("tempdir")
}

/// Write an executable fake `gallery-dl` script into `dir` and return its path.
/// `body` is the shell body (stdout/stderr/exit). The script is named
/// `gallery-dl` (or `gallery-dl.bin` on the managed path) — we just put it
/// on PATH via SCRAPMF_GALLERY_DL.
#[allow(dead_code)]
pub fn fake_gallery_dl(dir: &Path, body: &str) -> PathBuf {
    let path = dir.join("fake-gallery-dl");
    let script = format!("#!/bin/sh\n{body}\n");
    fs::write(&path, script).expect("write fake");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perm = fs::metadata(&path).expect("meta").permissions();
        perm.set_mode(0o755);
        fs::set_permissions(&path, perm).expect("chmod");
    }
    path
}

/// Build a Command for scrapmf with isolated XDG and optional backend override.
#[allow(dead_code)]
pub fn scrapmf_cmd(xdg: &Path, backend: Option<&Path>) -> Command {
    let mut cmd = Command::new(scrapmf_bin());
    cmd.env("XDG_CONFIG_HOME", xdg);
    cmd.env("SCRAPMF_NO_INIT", "1"); // avoid side effects; tests seed manually if needed
    if let Some(b) = backend {
        cmd.env("SCRAPMF_GALLERY_DL", b);
    }
    cmd
}
