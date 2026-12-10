#![allow(clippy::expect_used, clippy::unwrap_used, clippy::expect_fun_call)]
mod common;

use common::{fake_gallery_dl, scrapmf_bin, temp_xdg};
use std::process::Command;

#[test]
fn two_consecutive_runs_succeed() {
    let xdg = temp_xdg();
    let backend_dir = temp_xdg();
    let fake = fake_gallery_dl(backend_dir.path(), "echo \"/tmp/out/file1.jpg\"\nexit 0");

    for _ in 0..2 {
        let out = Command::new(scrapmf_bin())
            .args(["scrape", "https://example.com/gallery"])
            .env("XDG_CONFIG_HOME", xdg.path())
            .env("SCRAPMF_NO_INIT", "1")
            .env("SCRAPMF_GALLERY_DL", &fake)
            .output()
            .expect("run");
        assert!(
            out.status.success(),
            "run failed: {:?}\nstdout: {}\nstderr: {}",
            out.status.code(),
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
}
