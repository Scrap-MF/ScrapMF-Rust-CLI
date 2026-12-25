//! Optional site-provider plugins, installed into scrapmf's OWN managed
//! environment (never the user's system Python) — same philosophy as the
//! bundled gallery-dl backend.
//!
//! Plugins known to scrapmf:
//!   - `threads` (upstream package `threadstractormf`)
//!   - `tiktok`  (upstream package `tikstractormf`)
//!   - `termux-scan` (external `termux-media-scan` binary, opt-in)
//!
//! Layout under `$XDG_DATA_HOME/scrapmf/`:
//! ```text
//!   plugins/threads/venv/     dedicated virtualenv (python3 -m venv)
//!   plugins/threads/version   installed pin, e.g. "v1.2.0"
//!   bin/threadstractormf      entry-point link to the venv binary
//! ```
//!
//! Binary resolution mirrors [`crate::application::backend`]: env override
//! `SCRAPMF_THREADS_BIN` beats the managed install beats a PATH fallback.
//!
//! A plugin is *enabled* when its managed venv exists AND the user has not
//! toggled it off (`[plugins] threads_disabled`). While not enabled, every
//! threads UI surface (site menus, cookies prompts, startup site template)
//! hides itself; direct threads URLs fail with an actionable message.
//!
//! Removing the plugin deletes the whole `plugins/threads/` tree — using
//! threads again requires reinstalling from scratch.

use anyhow::Context;
use std::path::{Path, PathBuf};

/// Exact upstream release scrapmf installs. Bump manually per scrapmf
/// release (same policy as `application::backend::GALLERY_DL_PIN`).
pub const THREADSTRACTOR_PIN: &str = "1.6.0";

/// Exact upstream release of the tiktok plugin scrapmf installs.
pub const TIKSTRACTOR_PIN: &str = "1.7.2";

/// Public PyPI spec used by `pip install` during Enable (tiktok).
pub const TIKSTRACTOR_SPEC: &str = "tikstractormf[browser,antibot]==1.7.2";

/// One observable step of a plugin install/update.
///
/// The CLI wrapper prints these directly; the interactive Plugins menu routes
/// them into a full-screen log box instead of letting Python draw over the TUI.
#[derive(Debug, Clone)]
pub enum InstallEvent {
    /// Human-readable phase shown above the install log.
    Phase(String),
    /// A stdout line from a Python/pip/Playwright subprocess.
    Stdout(String),
    /// A stderr line from a Python/pip/Playwright subprocess.
    Stderr(String),
    /// A non-fatal install warning (for example, Chromium download failure).
    Warning(String),
    /// Final success message.
    Success(String),
}

fn print_install_event(event: InstallEvent) {
    use crate::output;
    match event {
        InstallEvent::Phase(msg) => output::print_info(&msg),
        InstallEvent::Stdout(line) => println!("{line}"),
        InstallEvent::Stderr(line) => eprintln!("{line}"),
        InstallEvent::Warning(msg) => output::print_help(&msg),
        InstallEvent::Success(msg) => output::print_success(&msg),
    }
}

fn run_install_command(
    progress: &mut dyn FnMut(InstallEvent),
    binary: &str,
    args: &[std::ffi::OsString],
) -> Result<std::process::ExitStatus, crate::error::ScrapmfError> {
    crate::process::Executor::run_checked_streaming(
        binary,
        args,
        crate::process::ProcessLimits::streaming(),
        &mut |stream, line| {
            let event = match stream {
                crate::process::executor::LineStream::Stdout => {
                    InstallEvent::Stdout(line.to_string())
                }
                crate::process::executor::LineStream::Stderr => {
                    InstallEvent::Stderr(line.to_string())
                }
            };
            progress(event);
        },
    )
}

/// A local installation may differ from the pinned marker. Check the CLI
/// actually selected for execution before entrusting it with a session.
pub fn supports_stop_on_restriction(binary: &Path) -> bool {
    crate::process::Executor::run_capturing(
        &binary.to_string_lossy(),
        &[std::ffi::OsString::from("--help")],
    )
    .is_ok_and(|output| {
        output.status.success()
            && String::from_utf8_lossy(&output.stdout).contains("--stop-on-restriction")
    })
}

// ─── Plugin registry ────────────────────────────────────────────────────────

/// Static descriptor for a plugin. Adding a new plugin = one entry here plus
/// its state/install dispatch; menus render straight from this registry.
#[derive(Debug, Clone)]
pub struct PluginDef {
    /// Stable identifier (config keys, dispatch).
    pub id: &'static str,
    /// Display name shown in menus.
    pub title: &'static str,
    /// Vendor line, e.g. "MFApplications".
    pub vendor: &'static str,
    /// Pinned version this plugin installs, if any (e.g. "v1.2.0").
    /// `None` for plugins that wrap an external binary (termux-scan).
    pub pin: Option<&'static str>,
}

/// Every plugin scrapmf knows about, in menu order.
pub const REGISTRY: &[PluginDef] = &[
    PluginDef {
        id: "threads",
        title: "ThreadstractorMF",
        vendor: "MFApplications",
        pin: Some(THREADSTRACTOR_PIN),
    },
    PluginDef {
        id: "tiktok",
        title: "Tikstractormf",
        vendor: "MFApplications",
        pin: Some(TIKSTRACTOR_PIN),
    },
    PluginDef {
        id: "termux-scan",
        title: "Termux MediaScan",
        vendor: "Termux",
        pin: None,
    },
];

/// Look up a plugin by id.
pub fn by_id(id: &str) -> Option<&'static PluginDef> {
    REGISTRY.iter().find(|p| p.id == id)
}

/// Public git source used by `pip install` during Enable.
pub const THREADSTRACTOR_REPO: &str = "https://github.com/ExtractorsMF/ThreadstractorMF";

const PKG_SPEC: &str = "threadstractormf[browser]==1.6.0";

/// Lifecycle state of the threads plugin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PluginState {
    /// No managed venv — threads surfaces hidden everywhere.
    NotInstalled,
    /// Managed venv exists but the user toggled it off; files are kept.
    Disabled,
    /// Active; carries the installed pin read from the version file.
    Enabled(String),
}

// ─── Paths ──────────────────────────────────────────────────────────────────

/// Base dir for plugin payloads: `$XDG_DATA_HOME/scrapmf/plugins`.
fn plugins_base() -> Option<PathBuf> {
    dirs::data_dir().map(|p| p.join("scrapmf/plugins"))
}

/// Per-plugin dir: `…/scrapmf/plugins/<name>` (name: "threads").
fn plugin_dir(name: &str) -> Option<PathBuf> {
    plugins_base().map(|p| p.join(name))
}

fn threads_venv() -> Option<PathBuf> {
    plugin_dir("threads").map(|p| p.join("venv"))
}

fn threads_version_file() -> Option<PathBuf> {
    plugin_dir("threads").map(|p| p.join("version"))
}

fn tiktok_venv() -> Option<PathBuf> {
    plugin_dir("tiktok").map(|p| p.join("venv"))
}

fn tiktok_version_file() -> Option<PathBuf> {
    plugin_dir("tiktok").map(|p| p.join("version"))
}

fn tiktok_binary_path() -> Option<PathBuf> {
    let name = if cfg!(windows) {
        "tikstractormf.exe"
    } else {
        "tikstractormf"
    };
    dirs::data_dir().map(|p| p.join("scrapmf/bin").join(name))
}

fn tiktok_venv_binary() -> Option<PathBuf> {
    tiktok_venv().map(|venv| {
        #[cfg(windows)]
        let p = venv.join("Scripts").join("tikstractormf.exe");
        #[cfg(not(windows))]
        let p = venv.join("bin").join("tikstractormf");
        p
    })
}

/// Managed entry point exposed next to the gallery-dl backend:
/// `…/scrapmf/bin/threadstractormf`.
fn managed_binary_path() -> Option<PathBuf> {
    let name = if cfg!(windows) {
        "threadstractormf.exe"
    } else {
        "threadstractormf"
    };
    dirs::data_dir().map(|p| p.join("scrapmf/bin").join(name))
}

/// The actual executable inside the venv (platform-aware).
fn venv_binary() -> Option<PathBuf> {
    let venv = threads_venv()?;
    #[cfg(windows)]
    let p = venv.join("Scripts").join("threadstractormf.exe");
    #[cfg(not(windows))]
    let p = venv.join("bin").join("threadstractormf");
    Some(p)
}

// ─── State ──────────────────────────────────────────────────────────────────

/// Pure state computation — unit-testable without touching the filesystem.
fn compute_state(installation_ready: bool, disabled: bool) -> PluginState {
    let version = threads_version_file()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .unwrap_or_default();
    compute_state_with(installation_ready, disabled, &version)
}

/// Pure state from injected inputs (no filesystem access).
fn compute_state_with(installation_ready: bool, disabled: bool, version_file: &str) -> PluginState {
    match (
        installation_ready && !version_file.trim().is_empty(),
        disabled,
    ) {
        (false, _) => PluginState::NotInstalled,
        (true, true) => PluginState::Disabled,
        (true, false) => {
            let trimmed = version_file.trim();
            PluginState::Enabled(trimmed.to_string())
        }
    }
}

/// Current threads plugin lifecycle state (filesystem + config).
pub fn threads_state() -> PluginState {
    let installation_ready = threads_venv().is_some_and(|p| p.is_dir())
        && venv_binary().is_some_and(|p| p.is_file())
        && threads_version_file()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .is_some_and(|v| !v.trim().is_empty());
    let disabled = crate::config::load()
        .map(|c| c.plugins.threads_disabled)
        .unwrap_or(false);
    compute_state(installation_ready, disabled)
}

/// Shorthand used by UI gating: true only when the plugin can be used.
pub fn threads_enabled() -> bool {
    matches!(threads_state(), PluginState::Enabled(_))
}

fn compute_tiktok_state(installation_ready: bool, disabled: bool) -> PluginState {
    let version = tiktok_version_file()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .unwrap_or_default();
    compute_tiktok_state_with(installation_ready, disabled, &version)
}

fn compute_tiktok_state_with(
    installation_ready: bool,
    disabled: bool,
    version: &str,
) -> PluginState {
    match (installation_ready && !version.trim().is_empty(), disabled) {
        (false, _) => PluginState::NotInstalled,
        (true, true) => PluginState::Disabled,
        (true, false) => {
            let trimmed = version.trim();
            PluginState::Enabled(trimmed.to_string())
        }
    }
}

pub fn tiktok_state() -> PluginState {
    let installation_ready = tiktok_venv().is_some_and(|p| p.is_dir())
        && tiktok_venv_binary().is_some_and(|p| p.is_file())
        && tiktok_version_file()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .is_some_and(|v| !v.trim().is_empty());
    let disabled = crate::config::load()
        .map(|c| c.plugins.tiktok_disabled)
        .unwrap_or(false);
    compute_tiktok_state(installation_ready, disabled)
}

pub fn tiktok_enabled() -> bool {
    matches!(tiktok_state(), PluginState::Enabled(_))
}

// ─── Termux MediaScan (lightweight, no venv) ──────────────────────────────────

/// Whether this process runs inside Termux. Public because the gallery scan
/// reasons about Android-only storage visibility.
pub fn is_termux_env() -> bool {
    std::env::var_os("TERMUX_VERSION").is_some()
        || std::env::var_os("PREFIX").is_some_and(|p| p.to_string_lossy().contains("com.termux"))
}

/// Whether termux-media-scan is usable on this host (Termux + binary present).
/// The env override counts as present: it is how the binary is located when
/// it is not on PATH, and the scan itself resolves it the same way.
pub fn is_termux_available() -> bool {
    std::env::var_os("SCRAPMF_TERMUX_SCAN_BIN").is_some_and(|p| !p.is_empty())
        || which::which("termux-media-scan").is_ok()
}

/// Current termux-scan plugin state (no venv, just toggle + binary check).
pub fn termux_scan_state() -> PluginState {
    let disabled = crate::config::load()
        .map(|c| c.plugins.termux_scan_disabled)
        .unwrap_or(true); // disabled by default (opt-in)
    if disabled {
        return PluginState::Disabled;
    }
    if is_termux_available() {
        PluginState::Enabled("termux-media-scan".to_string())
    } else if is_termux_env() {
        // Termux without termux-api installed — show as NotInstalled with help
        PluginState::NotInstalled
    } else {
        // Non-Termux: treat as Disabled (silent no-op, never fails)
        PluginState::Disabled
    }
}

pub fn termux_scan_enabled() -> bool {
    matches!(termux_scan_state(), PluginState::Enabled(_))
}

pub fn set_termux_scan_disabled(disabled: bool) -> anyhow::Result<()> {
    crate::config::update(|cfg| {
        cfg.plugins.termux_scan_disabled = disabled;
    })
}

// ─── Binary resolution ──────────────────────────────────────────────────────

/// Resolve the threads provider binary.
///
/// Priority: `SCRAPMF_THREADS_BIN` env override > managed venv entry point >
/// `threadstractormf` on PATH (dev convenience). Errors carry install hints;
/// callers should have gated UI flows behind [`threads_enabled`] already.
pub fn resolve_binary() -> anyhow::Result<PathBuf> {
    if let Ok(p) = std::env::var("SCRAPMF_THREADS_BIN") {
        let path = PathBuf::from(p);
        if path.is_file() {
            return Ok(path);
        }
    }
    if let Some(managed) = managed_binary_path()
        && managed.is_file()
    {
        return Ok(managed);
    }
    if let Some(venv_bin) = venv_binary()
        && venv_bin.is_file()
    {
        return Ok(venv_bin);
    }
    if let Ok(path) = which::which("threadstractormf") {
        return Ok(path);
    }
    anyhow::bail!(
        "threads plugin is not enabled. Enable it in scrapmf → Plugins (installs \
         threadstractormf {THREADSTRACTOR_PIN} into a dedicated scrapmf venv)"
    )
}

pub fn resolve_tiktok_binary() -> anyhow::Result<PathBuf> {
    if let Ok(p) = std::env::var("SCRAPMF_TIKTOK_BIN") {
        let path = PathBuf::from(p);
        if path.is_file() {
            return Ok(path);
        }
    }
    if let Some(managed) = tiktok_binary_path()
        && managed.is_file()
    {
        return Ok(managed);
    }
    if let Some(venv_bin) = tiktok_venv_binary()
        && venv_bin.is_file()
    {
        return Ok(venv_bin);
    }
    if let Ok(path) = which::which("tikstractormf") {
        return Ok(path);
    }
    anyhow::bail!(
        "tiktok plugin is not enabled. Enable it in scrapmf → Plugins (installs \
         tikstractormf {TIKSTRACTOR_PIN} into a dedicated scrapmf venv)"
    )
}

// ─── Install / update / remove ──────────────────────────────────────────────

/// Install (or re-install/update) the threads plugin at the pinned version.
///
/// Steps: create venv → `pip install` pinned package (+ `[browser]` extra so
/// the Playwright fallback works) → download Chromium into the shared
/// ms-playwright cache (~150MB, skipped automatically when already present)
/// → smoke-launch headless Chromium → expose the entry point → create the
/// threads site template. Output goes through [`InstallEvent`] so the CLI can
/// print it while the interactive menu can render it inside its own box.
pub fn install() -> anyhow::Result<()> {
    install_with_progress(&mut print_install_event)
}

/// As [`install`], reporting each phase and subprocess line to `progress`.
pub fn install_with_progress(progress: &mut dyn FnMut(InstallEvent)) -> anyhow::Result<()> {
    let venv =
        threads_venv().ok_or_else(|| anyhow::anyhow!("cannot determine scrapmf data dir"))?;
    std::fs::create_dir_all(&venv)?;
    crate::config::restrict_perms(&venv, true);
    progress(InstallEvent::Phase(crate::i18n::tf(
        "plugins_creating_venv",
        &[("path", &venv.display().to_string())],
    )));
    let python = if cfg!(windows) { "python" } else { "python3" };
    run_install_command(
        progress,
        python,
        &["-m".into(), "venv".into(), venv.as_os_str().to_owned()],
    )?;

    let pip = venv_pip(&venv);
    progress(InstallEvent::Phase(crate::i18n::tf(
        "plugins_installing_threads",
        &[("pin", THREADSTRACTOR_PIN)],
    )));
    run_install_command(progress, &pip.0, &pip.1)?;

    // Chromium for the Playwright DOM fallback. Shared user-level cache:
    // re-runs are cheap when it already exists.
    progress(InstallEvent::Phase(crate::i18n::t(
        "plugins_downloading_chromium",
    )));
    let pw_install = playwright_cli(&venv);
    if let Err(e) = run_install_command(progress, &pw_install.0, &pw_install.1) {
        progress(InstallEvent::Warning(crate::i18n::tf(
            "plugins_chromium_download_failed",
            &[("e", &e.to_string()), ("pw", pw_install.0.as_str())],
        )));
    }

    // Smoke test: headless launch proves browser + system libs are usable.
    let py = venv_python(&venv);
    progress(InstallEvent::Phase(crate::i18n::t(
        "plugins_verifying_chromium",
    )));
    run_install_command(progress, &py.0, &py.1)?;

    // Expose the entry point where doctor/backend look for it.
    let src =
        venv_binary().ok_or_else(|| anyhow::anyhow!("cannot determine Threads entry point"))?;
    verify_plugin_cli_version(&src, THREADSTRACTOR_PIN, "Threads")?;
    anyhow::ensure!(
        supports_stop_on_restriction(&src),
        "Threads lacks --stop-on-restriction"
    );
    let dst = managed_binary_path()
        .ok_or_else(|| anyhow::anyhow!("cannot determine managed Threads entry point"))?;
    if let Some(parent) = dst.parent() {
        std::fs::create_dir_all(parent)?;
        crate::config::restrict_perms(parent, true);
    }
    let _ = std::fs::remove_file(&dst);
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&src, &dst)
            .or_else(|_| std::fs::copy(&src, &dst).map(|_| ()))?;
    }
    #[cfg(windows)]
    {
        std::fs::copy(&src, &dst)?;
    }
    if let Some(vf) = threads_version_file() {
        std::fs::write(vf, THREADSTRACTOR_PIN)?;
    }

    // Re-enable in config in case it was toggled off before.
    set_disabled(false)?;

    // Site template lives only while the plugin exists.
    crate::config::ensure_threads_site()?;
    progress(InstallEvent::Success(crate::i18n::tf(
        "plugins_threads_enabled",
        &[("pin", THREADSTRACTOR_PIN)],
    )));
    Ok(())
}

/// Install (or re-install/update) the tiktok plugin at the pinned version.
pub fn install_tiktok() -> anyhow::Result<()> {
    install_tiktok_with_progress(&mut print_install_event)
}

/// As [`install_tiktok`], reporting each phase and subprocess line to `progress`.
pub fn install_tiktok_with_progress(progress: &mut dyn FnMut(InstallEvent)) -> anyhow::Result<()> {
    let venv = tiktok_venv().ok_or_else(|| anyhow::anyhow!("cannot determine scrapmf data dir"))?;
    std::fs::create_dir_all(&venv)?;
    crate::config::restrict_perms(&venv, true);
    progress(InstallEvent::Phase(crate::i18n::tf(
        "plugins_creating_venv",
        &[("path", &venv.display().to_string())],
    )));
    let python = if cfg!(windows) { "python" } else { "python3" };
    run_install_command(
        progress,
        python,
        &["-m".into(), "venv".into(), venv.as_os_str().to_owned()],
    )?;

    let pip = venv_python_pip(&venv);
    progress(InstallEvent::Phase(crate::i18n::tf(
        "plugins_installing_tiktok",
        &[("pin", TIKSTRACTOR_PIN)],
    )));
    run_install_command(progress, &pip.0, &pip.1)?;

    // Playwright/Chromium for the optional browser fallback. Best-effort.
    progress(InstallEvent::Phase(crate::i18n::t(
        "plugins_downloading_chromium",
    )));
    let pw_install = playwright_cli(&venv);
    if let Err(e) = run_install_command(progress, &pw_install.0, &pw_install.1) {
        progress(InstallEvent::Warning(crate::i18n::tf(
            "plugins_chromium_download_failed",
            &[("e", &e.to_string()), ("pw", pw_install.0.as_str())],
        )));
    }

    // Smoke test and verify the pinned CLI before writing the installed marker.
    let bin = tiktok_venv_binary()
        .ok_or_else(|| anyhow::anyhow!("cannot determine TikTok entry point"))?;
    verify_plugin_cli_version(&bin, TIKSTRACTOR_PIN, "TikTok")?;
    anyhow::ensure!(
        supports_stop_on_restriction(&bin),
        "TikTok lacks --stop-on-restriction"
    );

    if let Some(vf) = tiktok_version_file() {
        std::fs::write(&vf, TIKSTRACTOR_PIN)?;
    }

    if let (Some(src), Some(dst)) = (tiktok_venv_binary(), tiktok_binary_path()) {
        if let Some(parent) = dst.parent() {
            std::fs::create_dir_all(parent)?;
            crate::config::restrict_perms(parent, true);
        }
        let _ = std::fs::remove_file(&dst);
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&src, &dst)
                .or_else(|_| std::fs::copy(&src, &dst).map(|_| ()))?;
        }
        #[cfg(windows)]
        {
            std::fs::copy(&src, &dst)?;
        }
    }

    set_tiktok_disabled(false)?;
    crate::config::ensure_tiktok_site()?;
    progress(InstallEvent::Success(crate::i18n::tf(
        "plugins_tiktok_enabled",
        &[("pin", TIKSTRACTOR_PIN)],
    )));
    Ok(())
}

fn verify_plugin_cli_version(binary: &Path, expected: &str, plugin: &str) -> anyhow::Result<()> {
    anyhow::ensure!(
        binary.is_file(),
        "{plugin} package installation produced no CLI entry point"
    );
    let output = crate::process::Executor::run_capturing(
        &binary.to_string_lossy(),
        &[std::ffi::OsString::from("--version")],
    )
    .with_context(|| format!("{plugin} CLI version probe failed for {}", binary.display()))?;
    anyhow::ensure!(
        output.status.success(),
        "{plugin} CLI version probe failed: {}",
        output.status
    );
    let reported = String::from_utf8_lossy(&output.stdout);
    anyhow::ensure!(
        reported.split_whitespace().any(|token| token == expected),
        "{plugin} CLI version mismatch: expected {expected}, got {}",
        reported.trim()
    );
    Ok(())
}

/// Delete the tiktok plugin payload completely.
pub fn remove_tiktok() -> anyhow::Result<()> {
    if let Some(dir) = plugin_dir("tiktok")
        && dir.exists()
    {
        std::fs::remove_dir_all(&dir)?;
    }
    if let Some(link) = tiktok_binary_path() {
        let _ = std::fs::remove_file(link);
    }
    Ok(())
}

pub fn set_tiktok_disabled(disabled: bool) -> anyhow::Result<()> {
    crate::config::update(|cfg| {
        cfg.plugins.tiktok_disabled = disabled;
    })
}

/// Delete the plugin payload completely (venv, version marker, entry point).
/// Re-enabling afterwards performs a fresh install.
pub fn remove() -> anyhow::Result<()> {
    if let Some(dir) = plugin_dir("threads")
        && dir.exists()
    {
        std::fs::remove_dir_all(&dir)?;
    }
    if let Some(link) = managed_binary_path() {
        let _ = std::fs::remove_file(link);
    }
    Ok(())
}

/// Toggle the user-facing enable flag without touching installed files.
pub fn set_disabled(disabled: bool) -> anyhow::Result<()> {
    crate::config::update(|cfg| {
        cfg.plugins.threads_disabled = disabled;
    })
}

// ─── Interactive menu ───────────────────────────────────────────────────────
// UI lives in `cli/interactive/plugins.rs`; this module stays logic-only.

// ─── venv tool paths ────────────────────────────────────────────────────────

fn venv_python(venv: &Path) -> (String, Vec<std::ffi::OsString>) {
    #[cfg(windows)]
    let py = venv.join("Scripts").join("python.exe");
    #[cfg(not(windows))]
    let py = venv.join("bin").join("python");
    let script = "from playwright.sync_api import sync_playwright; \
                  p = sync_playwright().start(); \
                  b = p.chromium.launch(headless=True); b.close(); p.stop()";
    (
        py.to_string_lossy().into_owned(),
        vec!["-c".into(), script.into()],
    )
}

fn venv_pip(venv: &Path) -> (String, Vec<std::ffi::OsString>) {
    #[cfg(windows)]
    let py = venv.join("Scripts").join("python.exe");
    #[cfg(not(windows))]
    let py = venv.join("bin").join("python");
    // browser-cookie3 is required by threadstractormf.auth.load_from_browser
    // but upstream's `[browser]` extra only ships playwright (fixed upstream
    // in a later release); install it explicitly so cookie loading works.
    (
        py.to_string_lossy().into_owned(),
        vec![
            "-m".into(),
            "pip".into(),
            "install".into(),
            "--upgrade".into(),
            PKG_SPEC.into(),
            "browser-cookie3>=0.20".into(),
        ],
    )
}

fn venv_python_pip(venv: &Path) -> (String, Vec<std::ffi::OsString>) {
    #[cfg(windows)]
    let py = venv.join("Scripts").join("python.exe");
    #[cfg(not(windows))]
    let py = venv.join("bin").join("python");
    (
        py.to_string_lossy().into_owned(),
        vec![
            "-m".into(),
            "pip".into(),
            "install".into(),
            "--upgrade".into(),
            TIKSTRACTOR_SPEC.into(),
        ],
    )
}

fn playwright_cli(venv: &Path) -> (String, Vec<std::ffi::OsString>) {
    #[cfg(windows)]
    let cli = venv.join("Scripts").join("playwright.exe");
    #[cfg(not(windows))]
    let cli = venv.join("bin").join("playwright");
    (
        cli.to_string_lossy().into_owned(),
        vec!["install".into(), "chromium".into()],
    )
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn state_matrix() {
        assert_eq!(
            compute_state_with(false, false, ""),
            PluginState::NotInstalled
        );
        assert_eq!(
            compute_state_with(false, true, "v1.4.0"),
            PluginState::NotInstalled
        );
        assert_eq!(
            compute_state_with(true, true, "v1.4.0"),
            PluginState::Disabled
        );
        match compute_state_with(true, false, "v1.4.0") {
            PluginState::Enabled(v) => assert_eq!(v, "v1.4.0"),
            other => panic!("expected Enabled, got {other:?}"),
        }
        assert_eq!(
            compute_state_with(false, false, ""),
            PluginState::NotInstalled,
            "an incomplete venv must not appear enabled"
        );
        assert_eq!(
            compute_state_with(true, false, ""),
            PluginState::NotInstalled,
            "an installation without its version marker is incomplete"
        );
        assert_eq!(
            compute_tiktok_state_with(true, false, ""),
            PluginState::NotInstalled,
            "TikTok also requires a version marker"
        );
        assert_eq!(
            compute_tiktok_state_with(false, false, TIKSTRACTOR_PIN),
            PluginState::NotInstalled,
            "a TikTok venv without its CLI is incomplete"
        );
    }

    #[test]
    fn pkg_spec_pins_version() {
        assert!(PKG_SPEC.contains(&format!("=={THREADSTRACTOR_PIN}")));
        assert!(PKG_SPEC.starts_with("threadstractormf[browser]"));
        assert!(TIKSTRACTOR_SPEC.contains(&format!("=={TIKSTRACTOR_PIN}")));
    }

    #[test]
    fn repo_url_is_public_https() {
        assert!(THREADSTRACTOR_REPO.starts_with("https://github.com/"));
    }

    #[cfg(unix)]
    #[test]
    fn plugin_version_probe_requires_the_exact_successful_version() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().expect("tempdir");
        let binary = dir.path().join("threadstractormf");
        std::fs::write(&binary, "#!/bin/sh\nprintf 'threadstractormf 1.4.0\\n'\n")
            .expect("fake CLI");
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).expect("chmod");
        verify_plugin_cli_version(&binary, "1.4.0", "Threads").expect("matching version");

        std::fs::write(&binary, "#!/bin/sh\nprintf 'threadstractormf 1.4.01\\n'\n")
            .expect("wrong version CLI");
        let error = verify_plugin_cli_version(&binary, "1.4.0", "Threads")
            .expect_err("prefix-only match must fail");
        assert!(error.to_string().contains("version mismatch"));

        std::fs::write(
            &binary,
            "#!/bin/sh\nprintf 'threadstractormf 1.4.0\\n'\nexit 1\n",
        )
        .expect("failing version CLI");
        let error = verify_plugin_cli_version(&binary, "1.4.0", "Threads")
            .expect_err("nonzero probe must fail");
        assert!(format!("{error:#}").contains("version probe failed"));
    }
}
