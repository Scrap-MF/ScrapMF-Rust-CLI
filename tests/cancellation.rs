//! End-to-end raw-terminal cancellation with synthetic credentials/backends.
#![cfg(target_os = "linux")]
#![allow(clippy::expect_used)]
use std::os::unix::fs::PermissionsExt;

#[test]
fn spanish_dashboard_cancel_returns_130_and_preserves_archive() {
    dashboard_cancellation(false);
}

#[test]
fn external_sigterm_closes_dashboard_without_enter_and_preserves_archive() {
    dashboard_cancellation(true);
}

fn dashboard_cancellation(os_signal: bool) {
    let dir = tempfile::tempdir().expect("tempdir");
    let backend = dir.path().join("fake-gallery-dl");
    std::fs::write(&backend, r#"#!/usr/bin/env python3
import os, sys, sqlite3, time
if "--version" in sys.argv:
    print("1.32.19")
    sys.exit(0)
archive = sys.argv[sys.argv.index("--download-archive") + 1]
with sqlite3.connect(archive) as db:
    db.execute("INSERT OR IGNORE INTO archive(entry) VALUES (?)", ("instagram completed-before-cancel",))
with open(os.environ["SCRAPMF_TEST_READY"], "w") as marker:
    marker.write(str(os.getpid()))
time.sleep(60)
"#).expect("backend");
    std::fs::set_permissions(&backend, std::fs::Permissions::from_mode(0o700)).expect("chmod");
    let config = dir.path().join("config/scrapmf");
    std::fs::create_dir_all(&config).expect("config");
    std::fs::write(config.join("config.toml"), "[general]\nlanguage = 'es'\n").expect("config");
    let ready = dir.path().join("ready");
    let driver = r#"
import errno, fcntl, os, pty, select, signal, struct, sys, termios, time
binary, output, ready, os_signal = sys.argv[1:]
pid, terminal = pty.fork()
if pid == 0:
    os.execv(binary, [binary, "scrape", "https://www.instagram.com/person/", "--output", output])
finished = False
transcript = bytearray()
fcntl.ioctl(terminal, termios.TIOCSWINSZ, struct.pack("HHHH", 24, 100, 0, 0))
try:
    deadline = time.monotonic() + 15
    cancelled = False
    while time.monotonic() < deadline:
        ended, status = os.waitpid(pid, os.WNOHANG)
        if ended:
            finished = True
            assert os.waitstatus_to_exitcode(status) == 130, (status, cancelled, transcript.decode(errors="replace")[-6000:])
            break
        if not cancelled and os.path.exists(ready):
            if os_signal == "true":
                os.kill(pid, signal.SIGTERM)
            else:
                os.write(terminal, b"\x03")
            cancelled = True
        elif cancelled and os_signal != "true":
            # The dashboard intentionally waits for Enter after its worker stops.
            os.write(terminal, b"\r")
        if select.select([terminal], [], [], 0.1)[0]:
            try:
                transcript.extend(os.read(terminal, 65536))
            except OSError as error:
                if error.errno != errno.EIO:
                    raise
    assert finished, "cancellation timed out"
    assert cancelled, "backend never became ready"
finally:
    os.close(terminal)
    if os.path.exists(ready):
        with open(ready) as marker:
            backend = int(marker.read())
        try:
            os.killpg(backend, signal.SIGKILL)
        except ProcessLookupError:
            pass
    if not finished:
        try:
            os.killpg(pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
        os.waitpid(pid, 0)
"#;
    let output = std::process::Command::new("python3")
        .args(["-c", driver, env!("CARGO_BIN_EXE_scrapmf")])
        .arg(dir.path().join("media"))
        .arg(&ready)
        .arg(os_signal.to_string())
        .env("SCRAPMF_GALLERY_DL", backend)
        .env("SCRAPMF_TEST_READY", ready)
        .env("XDG_CONFIG_HOME", dir.path().join("config"))
        .env("XDG_DATA_HOME", dir.path().join("data"))
        .env("XDG_STATE_HOME", dir.path().join("state"))
        .env_remove("SCRAPMF_NO_INIT")
        .output()
        .expect("driver");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let keys =
        scrapmf::application::archive::load_keys(&config.join("archive/instagram/person.jsonl"))
            .expect("archive");
    assert!(keys.contains("instagram completed-before-cancel"));
}
