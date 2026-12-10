//! Browser channel registry — the single source of truth for locating browser
//! cookie databases and the OS keyring entries that decrypt them.
//!
//! Before this module the path list was duplicated in three places and the
//! copies had drifted: `config::cookies::chromium_paths` ignored
//! `XDG_CONFIG_HOME` and knew nothing about Brave Origin, while
//! `providers::browser` knew about Brave Origin and respected XDG, and
//! `commands::doctor` hardcoded `Brave-Browser` yet again. A user who migrated
//! to Brave Origin was silently pointed at the abandoned `Brave-Browser`
//! profile because that directory still existed. Everything now reads from
//! [`channels()`].
//!
//! Two facts drive the layout:
//!
//! * Browsers ship under several channels (`Brave-Browser`, `Brave-Origin`,
//!   `-Beta`, `-Nightly`, …) and each uses a *different* profile directory, so
//!   a channel is an explicit choice rather than a first-found guess.
//! * Chromium-family cookie values are `v11`-encrypted with a key held in the
//!   desktop keyring. The KWallet folder is **per product** (`Brave Keys`,
//!   `Chrome Keys`, …) and *not* the shared `Chromium Keys` — reading the
//!   wrong folder silently yields no key at all, which surfaces as
//!   "no cookies could be decrypted".

use std::path::{Path, PathBuf};

mod discovery;
pub use discovery::*;

/// One installable browser channel.
pub struct BrowserChannel {
    /// Stable key used by the CLI, config and cookie profiles.
    pub id: &'static str,
    /// Human label for menus and diagnostics.
    pub display: &'static str,
    /// Executable names to probe, most specific first.
    pub bins: &'static [&'static str],
    /// Profile roots relative to the config home, in priority order.
    pub rel_dirs: &'static [&'static str],
    /// Flatpak application id, for the sandboxed config home.
    pub flatpak_id: Option<&'static str>,
    /// Snap name, for the snap config home.
    pub snap_name: Option<&'static str>,
    /// Whether the cookie DB lives in a per-profile subdirectory.
    pub per_profile: bool,
    /// KWallet folders to try, most likely first.
    pub kwallet_folders: &'static [&'static str],
    /// KWallet entry name holding the safe-storage key.
    pub kwallet_key: &'static str,
    /// Secret Service `application` attribute candidates.
    pub secret_apps: &'static [&'static str],
}

const FIREFOX_BINS: &[&str] = &["firefox", "firefox-esr", "firefox-nightly"];
// Brave ships under many names, and each build owns its own profile directory.
// A channel counts as installed only when ITS binary and ITS cookie database
// both turn up, so the bin list must be per-channel rather than shared: with one
// shared list, `brave-origin-stable` satisfied the probe for plain `brave`, and
// the leftover profile directory of an uninstalled browser then looked like a
// working install. The de-branded Origin builds are the sharpest case — the
// system package installs `brave-origin-stable` and none of the branded names.
const BRAVE_BINS: &[&str] = &["brave", "brave-browser", "brave-browser-stable"];
const BRAVE_ORIGIN_BINS: &[&str] = &["brave-origin", "brave-origin-stable"];
const BRAVE_BETA_BINS: &[&str] = &["brave-beta", "brave-browser-beta"];
const BRAVE_NIGHTLY_BINS: &[&str] = &["brave-nightly", "brave-browser-nightly"];
const BRAVE_ORIGIN_BETA_BINS: &[&str] = &["brave-origin-beta"];
const BRAVE_ORIGIN_NIGHTLY_BINS: &[&str] = &["brave-origin-nightly"];

// Brave ships the same engine under many channel names. Each one keeps its own
// profile directory, but the KWallet entry is a single per-product record, so
// all of them share the folder/key pair and both `brave` and `brave-origin`
// are probed as Secret Service attributes (Brave Origin is a de-branded build
// and the attribute it registers has changed across releases).
const BRAVE_KWALLET_FOLDERS: &[&str] = &["Brave Keys", "Chromium Keys"];
const BRAVE_SECRET_APPS: &[&str] = &["brave", "brave-origin"];

macro_rules! brave_channel {
    ($id:literal, $display:literal, $rel:literal, $bins:expr) => {
        BrowserChannel {
            id: $id,
            display: $display,
            bins: $bins,
            rel_dirs: &[concat!("BraveSoftware/", $rel)],
            flatpak_id: Some("com.brave.Browser"),
            snap_name: Some("brave"),
            per_profile: true,
            kwallet_folders: BRAVE_KWALLET_FOLDERS,
            kwallet_key: "Brave Safe Storage",
            secret_apps: BRAVE_SECRET_APPS,
        }
    };
}

pub const CHANNELS: &[BrowserChannel] = &[
    brave_channel!("brave", "Brave", "Brave-Browser", BRAVE_BINS),
    brave_channel!(
        "brave-origin",
        "Brave Origin",
        "Brave-Origin",
        BRAVE_ORIGIN_BINS
    ),
    brave_channel!(
        "brave-beta",
        "Brave Beta",
        "Brave-Browser-Beta",
        BRAVE_BETA_BINS
    ),
    brave_channel!(
        "brave-nightly",
        "Brave Nightly",
        "Brave-Browser-Nightly",
        BRAVE_NIGHTLY_BINS
    ),
    brave_channel!(
        "brave-origin-beta",
        "Brave Origin Beta",
        "Brave-Origin-Beta",
        BRAVE_ORIGIN_BETA_BINS
    ),
    brave_channel!(
        "brave-origin-nightly",
        "Brave Origin Nightly",
        "Brave-Origin-Nightly",
        BRAVE_ORIGIN_NIGHTLY_BINS
    ),
    BrowserChannel {
        id: "chrome",
        display: "Chrome",
        bins: &["google-chrome", "google-chrome-stable", "chrome"],
        rel_dirs: &["google-chrome"],
        flatpak_id: Some("com.google.Chrome"),
        snap_name: Some("chrome"),
        per_profile: true,
        kwallet_folders: &["Chrome Keys", "Chromium Keys"],
        kwallet_key: "Chrome Safe Storage",
        secret_apps: &["chrome"],
    },
    BrowserChannel {
        id: "chromium",
        display: "Chromium",
        bins: &["chromium", "chromium-browser"],
        rel_dirs: &["chromium"],
        flatpak_id: Some("org.chromium.Chromium"),
        snap_name: Some("chromium"),
        per_profile: true,
        kwallet_folders: &["Chromium Keys"],
        kwallet_key: "Chromium Safe Storage",
        secret_apps: &["chromium"],
    },
    BrowserChannel {
        id: "edge",
        display: "Edge",
        bins: &[
            "microsoft-edge",
            "microsoft-edge-stable",
            "microsoft-edge-beta",
            "microsoft-edge-dev",
        ],
        rel_dirs: &["microsoft-edge"],
        flatpak_id: Some("com.microsoft.Edge"),
        snap_name: None,
        per_profile: true,
        kwallet_folders: &["Chrome Keys", "Chromium Keys"],
        kwallet_key: "Microsoft Edge Safe Storage",
        secret_apps: &["microsoft-edge"],
    },
    BrowserChannel {
        id: "vivaldi",
        display: "Vivaldi",
        bins: &["vivaldi", "vivaldi-stable"],
        rel_dirs: &["vivaldi"],
        flatpak_id: Some("com.vivaldi.Vivaldi"),
        snap_name: Some("vivaldi"),
        per_profile: true,
        kwallet_folders: &["Chrome Keys", "Chromium Keys"],
        kwallet_key: "Vivaldi Safe Storage",
        secret_apps: &["vivaldi-stable"],
    },
    BrowserChannel {
        id: "opera",
        display: "Opera",
        bins: &["opera", "opera-stable"],
        rel_dirs: &["opera"],
        flatpak_id: Some("com.opera.Opera"),
        snap_name: None,
        // Opera keeps its cookie DB at the profile root, not per profile.
        per_profile: false,
        kwallet_folders: &["Chromium Keys"],
        kwallet_key: "Opera Safe Storage",
        secret_apps: &["opera"],
    },
    BrowserChannel {
        id: "firefox",
        display: "Firefox",
        bins: FIREFOX_BINS,
        rel_dirs: &["mozilla/firefox"],
        flatpak_id: Some("org.mozilla.firefox"),
        snap_name: Some("firefox"),
        // Firefox is a separate code path (plaintext SQLite, no keyring).
        per_profile: true,
        kwallet_folders: &[],
        kwallet_key: "",
        secret_apps: &[],
    },
];

/// All channels that use the Chromium v10/v11 keyring encryption.
pub fn chromium_channels() -> impl Iterator<Item = &'static BrowserChannel> {
    CHANNELS.iter().filter(|c| c.id != "firefox")
}

pub fn find_channel(id: &str) -> Option<&'static BrowserChannel> {
    let id = id.to_lowercase();
    CHANNELS.iter().find(|c| c.id == id)
}

/// The browser *family* name gallery-dl accepts in `--cookies-from-browser`.
///
/// gallery-dl knows a fixed set of families, not channels: every Brave build
/// (`brave`, `brave-origin`, `brave-beta`, …) is `brave` to it. Passing a
/// channel id makes it reject the whole spec with `Unsupported browser` and
/// continue **without cookies**, which reaches the site as an anonymous
/// request and surfaces as an HTTP 403 that looks like an expired session.
pub fn gallery_dl_browser_name(ch: &BrowserChannel) -> Option<&'static str> {
    Some(match ch.id {
        "firefox" => "firefox",
        "chrome" => "chrome",
        "chromium" => "chromium",
        "edge" => "edge",
        "vivaldi" => "vivaldi",
        "opera" => "opera",
        id if id.starts_with("brave") => "brave",
        _ => return None,
    })
}

/// Filename of a channel's cookie database.
pub fn cookie_db_filename(ch: &BrowserChannel) -> &'static str {
    if ch.id == "firefox" {
        "cookies.sqlite"
    } else {
        "Cookies"
    }
}

/// Resolve a channel from a user-supplied label, tolerating case and spaces
/// ("Brave Origin" → `brave-origin`).
pub fn resolve_channel(input: &str) -> Option<&'static BrowserChannel> {
    let norm = |s: &str| -> String {
        s.chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .map(|c| c.to_ascii_lowercase())
            .collect()
    };
    let want = norm(input);
    CHANNELS
        .iter()
        .find(|c| norm(c.id) == want || norm(c.display) == want)
}

pub const KWALLET_CLIENTS: &[&str] = &[
    "kwalletctl6",
    "kwallet-query6",
    "kwalletctl5",
    "kwallet-query",
];

/// Candidate binaries, whether or not installed.
pub fn kwallet_clients() -> &'static [&'static str] {
    KWALLET_CLIENTS
}

/// A located cookie database plus the profile it came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CookieDb {
    pub path: PathBuf,
    /// Profile directory name (`Default`, `Profile 2`, …). Empty when the
    /// channel keeps the DB at the profile root.
    pub profile: String,
    /// Which packaging supplied it: `native`, `flatpak` or `snap`.
    pub origin: &'static str,
}

pub(crate) fn is_populated_db(path: &Path) -> bool {
    path.is_file()
        && std::fs::metadata(path)
            .map(|m| m.len() > 0)
            .unwrap_or(false)
}

