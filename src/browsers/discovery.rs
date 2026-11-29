use std::path::{Path, PathBuf};

use super::{BrowserChannel, CookieDb, CHANNELS, is_populated_db};

pub type Root = (PathBuf, &'static str);

// Re-export registry helpers used by tests in this module.
#[allow(unused_imports)]
pub use super::{find_channel, resolve_channel, gallery_dl_browser_name, cookie_db_filename, chromium_channels};

/// Config home, honouring `XDG_CONFIG_HOME`. This is what `dirs::config_dir`
/// does; it is wrapped here so every caller agrees on the definition.
pub fn config_home() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(dirs::config_dir)
        .unwrap_or_else(|| PathBuf::from("~/.config"))
}

/// Absolute $HOME, or None. Used for the sandboxed (Flatpak/snap) config homes
/// that are *not* under the XDG config dir.

/// Absolute $HOME, or None. Used for the sandboxed (Flatpak/snap) config homes
/// that are *not* under the XDG config dir.
pub fn home() -> Option<PathBuf> {
    dirs::home_dir()
}

/// A candidate profile root and which packaging supplied it.


pub fn roots_for(ch: &BrowserChannel, chome: &Path, home: Option<&Path>) -> Vec<Root> {
    let mut out = Vec::new();
    for rel in ch.rel_dirs {
        out.push((chome.join(rel), "native"));
        if let Some(id) = ch.flatpak_id
            && let Some(home) = home
        {
            out.push((
                home.join(".var/app").join(id).join("config").join(rel),
                "flatpak",
            ));
        }
        if let Some(snap) = ch.snap_name
            && let Some(home) = home
        {
            out.push((
                home.join("snap")
                    .join(snap)
                    .join("common")
                    .join(".config")
                    .join(rel),
                "snap",
            ));
        }
    }
    out
}

/// Candidate profile roots for a channel, resolved from the environment.

/// Candidate profile roots for a channel, resolved from the environment.
pub fn profile_roots(ch: &BrowserChannel) -> Vec<Root> {
    #[cfg(windows)]
    {
        let mut out = Vec::new();
        // Chromium-family browsers keep their profile in %LOCALAPPDATA%,
        // while Firefox keeps it in %APPDATA% (Roaming). Using data_dir() for
        // every channel pointed every Chromium lookup at the wrong place and
        // made `doctor` report no cookie databases on a stock Windows install.
        let data = if ch.id == "firefox" {
            dirs::data_dir()
        } else {
            dirs::data_local_dir()
        };
        if let Some(data) = data {
            for rel in windows_rel_dirs(ch) {
                out.push((data.join(rel), "native"));
            }
        }
        // Still include the (Linux-style) roots for WSL/compatibility.
        out.extend(roots_for(ch, &config_home(), home().as_deref()));
        out
    }
    #[cfg(not(windows))]
    {
        roots_for(ch, &config_home(), home().as_deref())
    }
}

#[cfg(windows)]

#[cfg(windows)]
fn windows_rel_dirs(ch: &BrowserChannel) -> &'static [&'static str] {
    match ch.id {
        "brave" => &["BraveSoftware/Brave-Browser/User Data"],
        // Brave Origin keeps its own User Data dir on Windows; fall back to the
        // stable dir only for installs that share it (mirrors Linux/macOS
        // rel_dirs and gallery-dl's dual-directory probe).
        "brave-origin" => &[
            "BraveSoftware/Brave-Origin/User Data",
            "BraveSoftware/Brave-Browser/User Data",
        ],
        "brave-beta" => &["BraveSoftware/Brave-Browser-Beta/User Data"],
        "brave-nightly" => &["BraveSoftware/Brave-Browser-Nightly/User Data"],
        "brave-origin-beta" => &[
            "BraveSoftware/Brave-Origin-Beta/User Data",
            "BraveSoftware/Brave-Browser-Beta/User Data",
        ],
        "brave-origin-nightly" => &[
            "BraveSoftware/Brave-Origin-Nightly/User Data",
            "BraveSoftware/Brave-Browser-Nightly/User Data",
        ],
        "chrome" => &["Google/Chrome/User Data"],
        "chromium" => &["Chromium/User Data"],
        "edge" => &["Microsoft/Edge/User Data"],
        "vivaldi" => &["Vivaldi/User Data"],
        "opera" => &["Opera Software/Opera Stable"],
        _ => &[],
    }
}

/// KWallet client binaries, newest generation first.
///
/// `kwallet-query` is the legacy KDE 4 tool and is absent from a modern Plasma 6
/// install, which ships `kwalletctl6`. Probing only the legacy name made KWallet
/// support look permanently broken on current KDE.

#[cfg(windows)]
fn windows_install_dirs(ch: &BrowserChannel) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let envs = ["PROGRAMFILES", "PROGRAMFILES(X86)", "LOCALAPPDATA"];
    for env in envs {
        let Ok(base) = std::env::var(env) else {
            continue;
        };
        let base = PathBuf::from(base);
        let candidates: &[&str] = match ch.id {
            "brave" | "brave-origin" => &["BraveSoftware/Brave-Browser/Application"],
            "brave-beta" | "brave-origin-beta" => &["BraveSoftware/Brave-Browser-Beta/Application"],
            "brave-nightly" | "brave-origin-nightly" => {
                &["BraveSoftware/Brave-Browser-Nightly/Application"]
            }
            "chrome" | "chromium" => &["Google/Chrome/Application", "Chromium/Application"],
            "edge" => &["Microsoft/Edge/Application"],
            "vivaldi" => &["Vivaldi/Application"],
            "opera" => &["Opera", "Programs/Opera", "Programs/Opera GX"],
            "firefox" => &["Mozilla Firefox"],
            _ => &[],
        };
        for rel in candidates {
            dirs.push(base.join(rel));
        }
    }
    dirs
}

#[cfg(windows)]

#[cfg(windows)]
fn windows_bin_candidates(ch: &BrowserChannel) -> &'static [&'static str] {
    match ch.id {
        "brave" | "brave-origin" => &["brave.exe", "brave-browser.exe"],
        "brave-beta" | "brave-origin-beta" => &["brave-beta.exe", "brave-browser-beta.exe"],
        "brave-nightly" | "brave-origin-nightly" => {
            &["brave-nightly.exe", "brave-browser-nightly.exe"]
        }
        "chrome" | "chromium" => &["chrome.exe", "chromium.exe"],
        "edge" => &["msedge.exe", "microsoft-edge.exe"],
        "vivaldi" => &["vivaldi.exe"],
        "opera" => &["opera.exe"],
        "firefox" => &["firefox.exe"],
        _ => &[],
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    fn temp_root() -> tempfile::TempDir {
        tempfile::TempDir::new().expect("tempdir")
    }

    fn touch(path: &Path) {
        std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        std::fs::write(path, b"x").expect("write");
    }

    fn set_mtime(path: &Path, secs: u64) {
        let file = std::fs::OpenOptions::new()
            .write(true)
            .open(path)
            .expect("open");
        file.set_modified(std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(secs))
            .expect("set mtime");
    }

    #[test]
    fn brave_origin_is_a_first_class_channel() {
        let ch = find_channel("brave-origin").expect("channel must exist");
        assert_eq!(ch.display, "Brave Origin");
        assert_eq!(ch.rel_dirs, &["BraveSoftware/Brave-Origin"]);
    }

    /// The regression that started all of this: Brave Origin existed on disk
    /// but the capture path only ever looked at Brave-Browser.
    #[test]
    fn origin_and_stable_are_distinct_roots() {
        let stable = find_channel("brave").expect("stable");
        let origin = find_channel("brave-origin").expect("origin");
        assert_ne!(stable.rel_dirs, origin.rel_dirs);
    }

    #[test]
    fn kwallet_folder_is_per_product_not_shared_chromium() {
        // Reading "Chromium Keys" for Brave is the bug that made decryption
        // fail on KDE: the folder is per product.
        for id in ["brave", "brave-origin", "brave-beta"] {
            let ch = find_channel(id).expect("channel");
            assert_eq!(
                ch.kwallet_folders.first().copied(),
                Some("Brave Keys"),
                "{id} must try 'Brave Keys' first"
            );
            assert!(
                ch.kwallet_folders.contains(&"Chromium Keys"),
                "{id} must still fall back to 'Chromium Keys'"
            );
        }
        let chrome = find_channel("chrome").expect("channel");
        assert_eq!(chrome.kwallet_folders.first().copied(), Some("Chrome Keys"));
        let chromium = find_channel("chromium").expect("channel");
        assert_eq!(
            chromium.kwallet_folders.first().copied(),
            Some("Chromium Keys")
        );
    }

    #[test]
    fn origin_probes_both_secret_service_attributes() {
        let ch = find_channel("brave-origin").expect("channel");
        assert!(ch.secret_apps.contains(&"brave"));
        assert!(ch.secret_apps.contains(&"brave-origin"));
    }

    #[test]
    fn opera_is_not_per_profile() {
        let ch = find_channel("opera").expect("channel");
        assert!(!ch.per_profile);
    }

    #[test]
    fn resolve_channel_tolerates_labels_and_case() {
        assert_eq!(
            resolve_channel("Brave Origin").map(|c| c.id),
            Some("brave-origin")
        );
        assert_eq!(
            resolve_channel("braveorigin").map(|c| c.id),
            Some("brave-origin")
        );
        assert_eq!(resolve_channel("  FIREFOX ").map(|c| c.id), Some("firefox"));
        assert!(resolve_channel("netscape").is_none());
    }

    #[test]
    fn every_channel_has_a_display_and_bins() {
        for c in CHANNELS {
            assert!(!c.display.is_empty(), "{} has no display", c.id);
            assert!(!c.bins.is_empty(), "{} has no bins", c.id);
            assert!(!c.rel_dirs.is_empty(), "{} has no rel_dirs", c.id);
            if c.id != "firefox" {
                assert!(!c.kwallet_key.is_empty(), "{} has no kwallet key", c.id);
            }
        }
    }

    #[test]
    fn channel_ids_are_unique() {
        let mut ids: Vec<&str> = CHANNELS.iter().map(|c| c.id).collect();
        ids.sort_unstable();
        let before = ids.len();
        ids.dedup();
        assert_eq!(before, ids.len(), "duplicate channel id in registry");
    }

    /// Every Brave channel must collapse to the one family gallery-dl knows.
    /// Passing `brave-origin` made gallery-dl discard the spec with
    /// "Unsupported browser" and send an anonymous request (HTTP 403).
    #[test]
    fn every_brave_channel_maps_to_gallery_dls_brave() {
        for ch in CHANNELS.iter().filter(|c| c.id.starts_with("brave")) {
            assert_eq!(
                gallery_dl_browser_name(ch),
                Some("brave"),
                "{} must map to 'brave'",
                ch.id
            );
        }
        assert_eq!(
            gallery_dl_browser_name(find_channel("firefox").expect("firefox")),
            Some("firefox")
        );
        assert_eq!(
            gallery_dl_browser_name(find_channel("chrome").expect("chrome")),
            Some("chrome")
        );
    }

    #[test]
    fn cookie_db_filename_follows_the_browser_family() {
        assert_eq!(
            cookie_db_filename(find_channel("firefox").expect("firefox")),
            "cookies.sqlite"
        );
        for id in ["brave", "brave-origin", "chrome", "chromium", "edge"] {
            assert_eq!(
                cookie_db_filename(find_channel(id).expect(id)),
                "Cookies",
                "{id} must read a Chromium-family database"
            );
        }
    }

    /// `profile_roots` must expand a channel into native + flatpak + snap, all
    /// of which can hold a real cookie DB.
    #[test]
    fn profile_roots_expand_packaging_variants() {
        let ch = find_channel("brave-origin").expect("channel");
        let chome = PathBuf::from("/home/tester/.config");
        let roots = roots_for(ch, &chome, Some(Path::new("/home/tester")));
        let s: Vec<String> = roots
            .iter()
            .map(|(p, o)| format!("{o}:{}", p.display()))
            .collect();
        assert!(
            s.iter()
                .any(|p| p == "native:/home/tester/.config/BraveSoftware/Brave-Origin"),
            "native root missing: {s:?}"
        );
        assert!(
            s.iter()
                .any(|p| p == "flatpak:/home/tester/.var/app/com.brave.Browser/config/BraveSoftware/Brave-Origin"),
            "flatpak root missing: {s:?}"
        );
        assert!(
            s.iter()
                .any(|p| p
                    == "snap:/home/tester/snap/brave/common/.config/BraveSoftware/Brave-Origin"),
            "snap root missing: {s:?}"
        );
    }

    /// The bug behind a VSCO 403: scrapmf read `Default` while gallery-dl read
    /// the profile the user actually had open, so the two processes sent
    /// different sessions. The newest populated database must win regardless of
    /// its directory name.
    #[test]
    fn find_cookie_db_prefers_the_newest_profile() {
        let dir = temp_root();
        let root = dir.path().join("BraveSoftware/Brave-Origin");
        touch(&root.join("Default/Cookies"));
        touch(&root.join("Profile 1/Cookies"));
        set_mtime(&root.join("Default/Cookies"), 1_700_000_000);
        set_mtime(&root.join("Profile 1/Cookies"), 1_800_000_000);

        let db = find_cookie_db_in(&[(root, "native")], true, "Cookies").expect("cookie db");
        assert_eq!(db.profile, "Profile 1");
        assert!(db.path.ends_with("Profile 1/Cookies"));
    }

    /// Default still wins when it is the one that was written last.
    #[test]
    fn find_cookie_db_keeps_default_when_it_is_the_newest() {
        let dir = temp_root();
        let root = dir.path().join("BraveSoftware/Brave-Browser");
        touch(&root.join("Default/Cookies"));
        touch(&root.join("Profile 3/Cookies"));
        set_mtime(&root.join("Profile 3/Cookies"), 1_700_000_000);
        set_mtime(&root.join("Default/Cookies"), 1_800_000_000);

        let db = find_cookie_db_in(&[(root, "native")], true, "Cookies").expect("cookie db");
        assert_eq!(db.profile, "Default");
    }

    #[test]
    fn find_cookie_db_falls_back_to_newest_non_default_profile() {
        let dir = temp_root();
        let root = dir.path().join("BraveSoftware/Brave-Origin");
        // No Default/ — only a secondary profile, which must still be found.
        touch(&root.join("Profile 7/Cookies"));

        let db = find_cookie_db_in(&[(root, "native")], true, "Cookies")
            .expect("cookie db must be found without Default");
        assert_eq!(db.profile, "Profile 7");
    }

    #[test]
    fn find_cookie_db_reports_none_when_absent() {
        let dir = temp_root();
        let roots = vec![(dir.path().join("nope"), "native")];
        assert!(find_cookie_db_in(&roots, true, "Cookies").is_none());
    }

    /// A zero-length `Default/Cookies` is what Chromium creates before first
    /// use. It must not shadow a populated secondary profile.
    #[test]
    fn empty_default_does_not_shadow_a_populated_profile() {
        let dir = temp_root();
        let root = dir.path().join("BraveSoftware/Brave-Browser");
        std::fs::create_dir_all(root.join("Default")).expect("mkdir");
        std::fs::write(root.join("Default/Cookies"), b"").expect("write");
        touch(&root.join("Profile 1/Cookies"));

        let db = find_cookie_db_in(&[(root, "native")], true, "Cookies")
            .expect("should fall through to the populated profile");
        assert_eq!(db.profile, "Profile 1");
    }

    /// The exact bug that blocked a Brave Origin user: the Origin profile had
    /// cookies but the search stopped at the abandoned Brave-Browser profile.
    #[test]
    fn origin_is_found_even_when_a_stale_stable_profile_exists() {
        let dir = temp_root();
        let stable = dir.path().join("BraveSoftware/Brave-Browser");
        let origin = dir.path().join("BraveSoftware/Brave-Origin");
        touch(&stable.join("Default/Cookies"));
        touch(&origin.join("Default/Cookies"));

        // Querying the Origin channel must return the Origin path, not the
        // stable one that happens to sort first on disk.
        let chome = dir.path();
        let roots = roots_for(find_channel("brave-origin").expect("channel"), chome, None);
        let db = find_cookie_db_in(&roots, true, "Cookies").expect("db");
        assert!(
            db.path.ends_with("Brave-Origin/Default/Cookies"),
            "resolved the wrong profile: {}",
            db.path.display()
        );
    }

    #[test]
    fn non_per_profile_channel_reads_root_level_db() {
        let dir = temp_root();
        let root = dir.path().join("opera");
        touch(&root.join("Cookies"));
        let db = find_cookie_db_in(&[(root, "native")], false, "Cookies").expect("db");
        assert_eq!(db.profile, "");
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod channel_bin_tests {
    use super::super::{CHANNELS, find_channel};

    /// A Brave Origin install publishes `brave-origin-stable` and none of the
    /// branded names. With those missing from the probe list the channel
    /// reported "not installed" while its profile directory was right there,
    /// which is how `doctor` and the browser picker both hid it.
    #[test]
    fn every_published_brave_name_is_probed_by_some_channel() {
        for expected in [
            "brave",
            "brave-browser",
            "brave-browser-stable",
            "brave-beta",
            "brave-browser-beta",
            "brave-nightly",
            "brave-browser-nightly",
            "brave-origin",
            "brave-origin-stable",
            "brave-origin-beta",
            "brave-origin-nightly",
        ] {
            assert!(
                CHANNELS
                    .iter()
                    .filter(|c| c.id.starts_with("brave"))
                    .any(|c| c.bins.contains(&expected)),
                "no Brave channel probes {expected}"
            );
        }
    }

    /// The regression this replaced: one shared bin list let
    /// `brave-origin-stable` satisfy the probe for plain `brave`, so an
    /// uninstalled browser whose profile directory survived looked installed —
    /// and selecting it sent a session that had been dead for two weeks.
    #[test]
    fn a_brave_channel_never_probes_another_channels_binary() {
        let branded = find_channel("brave").expect("channel exists");
        let origin = find_channel("brave-origin").expect("channel exists");
        assert!(
            !branded.bins.contains(&"brave-origin-stable"),
            "plain Brave must not be satisfied by the Origin binary"
        );
        assert!(
            !origin.bins.contains(&"brave-browser-stable"),
            "Brave Origin must not be satisfied by the branded binary"
        );
    }

    /// The de-branded builds keep their own profile directories, so the shared
    /// bin list must not collapse them: each channel still resolves its own.
    #[test]
    fn brave_channels_keep_distinct_profile_dirs() {
        let origin = find_channel("brave-origin").expect("channel exists");
        let branded = find_channel("brave").expect("channel exists");
        assert!(origin.rel_dirs[0].ends_with("Brave-Origin"));
        assert!(branded.rel_dirs[0].ends_with("Brave-Browser"));
        assert_ne!(origin.rel_dirs, branded.rel_dirs);
    }
}

/// The most recently modified file named `filename` under `root`, with the name
/// of the directory that contained it. Prefers the newest write time so a
/// freshly-used profile wins over a stale `Default`.
fn newest_cookie_db(root: &Path, filename: &str) -> Option<(PathBuf, String)> {
    let mut best: Option<(PathBuf, String, std::time::SystemTime)> = None;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let p = entry.path();
            // Do not follow symlinks: a crafted profile tree must not escape
            // the expected root or create traversal/DoS cycles.
            let is_real_dir = std::fs::symlink_metadata(&p)
                .map(|m| m.file_type().is_dir() && !m.file_type().is_symlink())
                .unwrap_or(false);
            if is_real_dir {
                stack.push(p);
            } else if p.file_name().is_some_and(|n| n == filename)
                && let Ok(md) = std::fs::metadata(&p)
                && md.len() > 0
            {
                let mtime = md.modified().unwrap_or(std::time::SystemTime::UNIX_EPOCH);
                // Chromium recently moved its cookie database under a `Network`
                // subdirectory (`.../Default/Network/Cookies`). The profile is
                // still `Default`, not `Network`, and gallery-dl expects the
                // profile directory rather than the `Network` folder.
                let profile = (|| {
                    let parent = p.parent()?;
                    let name = parent.file_name()?.to_string_lossy().into_owned();
                    if name == "Network" {
                        parent
                            .parent()
                            .and_then(|d| d.file_name())
                            .map(|n| n.to_string_lossy().into_owned())
                    } else {
                        Some(name)
                    }
                })()
                .unwrap_or_default();
                if best.as_ref().is_none_or(|(_, _, t)| mtime > *t) {
                    best = Some((p, profile, mtime));
                }
            }
        }
    }
    best.map(|(p, profile, _)| (p, profile))
}

/// A non-empty regular file. Chromium creates a zero-length `Default/Cookies`
/// before the first run, and that placeholder must not shadow a populated
/// secondary profile.

/// Locate a cookie DB among `roots`. Pure — see [`roots_for`].
///
/// Within a per-profile root the most recently written populated database
/// wins, matching gallery-dl's own `_find_most_recently_used_file`. A hard
/// preference for `Default` read a stale profile while the browser rotated its
/// session in the profile the user actually had open, and the site then
/// refused the old value with an HTTP 403.
pub fn find_cookie_db_in(roots: &[Root], per_profile: bool, filename: &str) -> Option<CookieDb> {
    for (root, origin) in roots {
        if !root.is_dir() {
            continue;
        }
        if per_profile {
            if let Some((path, profile)) = newest_cookie_db(root, filename) {
                return Some(CookieDb {
                    path,
                    profile,
                    origin,
                });
            }
        } else {
            let db = root.join(filename);
            if is_populated_db(&db) {
                return Some(CookieDb {
                    path: db,
                    profile: String::new(),
                    origin,
                });
            }
        }
    }
    None
}

/// Locate a channel's cookie database: the most recently modified populated
/// profile, the same one gallery-dl would read.

/// Locate a channel's cookie database: the most recently modified populated
/// profile, the same one gallery-dl would read.
pub fn find_cookie_db(ch: &BrowserChannel, filename: &str) -> Option<CookieDb> {
    find_cookie_db_in(&profile_roots(ch), ch.per_profile, filename)
}

/// All channels that actually have a cookie database on this machine.

/// All channels that actually have a cookie database on this machine.
pub fn available_channels(filename: &str) -> Vec<(&'static BrowserChannel, CookieDb)> {
    CHANNELS
        .iter()
        .filter_map(|c| find_cookie_db(c, filename).map(|db| (c, db)))
        .collect()
}

/// Whether an executable for a channel is on `$PATH`.

/// Whether an executable for a channel is on `$PATH`.
pub fn binary_for(ch: &BrowserChannel) -> Option<PathBuf> {
    #[cfg(windows)]
    {
        for name in windows_bin_candidates(ch) {
            if let Ok(p) = which::which(name) {
                return Some(p);
            }
        }
        // Many Windows browsers are installed under well-known locations but
        // are not on PATH (Brave, Chrome, Edge, ...). Probe those before
        // giving up so cookie capture keeps working on a stock Windows install.
        for dir in windows_install_dirs(ch) {
            for name in windows_bin_candidates(ch) {
                let p = dir.join(name);
                if p.is_file() {
                    return Some(p);
                }
            }
        }
    }
    ch.bins.iter().find_map(|b| which::which(b).ok())
}
