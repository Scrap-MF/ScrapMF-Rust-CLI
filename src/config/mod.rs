pub mod cookies;
mod layers;
pub mod model;
pub(crate) use layers::parse_error as layer_parse_error;
pub use layers::{LayerDiagnostic, LayerKind, LayerLoad};

pub(crate) use fs::restrict_perms;
pub use model::{Account, Config, General, Preset, Profile, RateLimit, Site, Task, TaskAccount};

use std::path::{Path, PathBuf};

use anyhow::Context;

pub(crate) mod fs;
mod migrations;
mod templates;
use fs::write_config_file;
pub use migrations::{
    migrate_all_sites_filenames, migrate_all_sites_highlights, migrate_inline_config_to_files,
    migrate_legacy_placeholders,
};
pub use templates::{
    ensure_example_sites, ensure_facebook_site, ensure_threads_site, ensure_tiktok_site,
    ensure_twitter_site, ensure_vsco_site, write_profile_file, write_task_file,
};

fn expand_tilde(path: &Path) -> PathBuf {
    crate::util::expand_tilde(path)
}

pub fn sites_dir() -> Option<PathBuf> {
    dirs::config_dir().map(|p| p.join("scrapmf/sites"))
}

pub fn profiles_dir() -> Option<PathBuf> {
    dirs::config_dir().map(|p| p.join("scrapmf/profiles"))
}

/// Saved tasks live beside profiles but never inside them: same one-file-per-
/// entry layout, different directory, different struct, different menus.
pub fn tasks_dir() -> Option<PathBuf> {
    dirs::config_dir().map(|p| p.join("scrapmf/tasks"))
}

fn pattern_matches(pattern: &str, raw: &str) -> bool {
    let pattern = pattern.trim();
    if pattern.is_empty() {
        return false;
    }
    let Ok(url) = url::Url::parse(raw) else {
        return false;
    };
    // Bare domains are host rules, never substrings of a query or another host.
    if !pattern.contains(['/', '?', '#', ':']) {
        let host = pattern.to_ascii_lowercase();
        return url
            .host_str()
            .is_some_and(|actual| actual == host || actual.ends_with(&format!(".{host}")));
    }
    let explicit_scheme = pattern.contains("://");
    let pattern = if explicit_scheme {
        pattern.to_string()
    } else {
        format!("https://{pattern}")
    };
    let Ok(pattern) = url::Url::parse(&pattern) else {
        return false;
    };
    if url.host_str() != pattern.host_str() {
        return false;
    }
    if (explicit_scheme && url.scheme() != pattern.scheme())
        || (pattern.port().is_some()
            && url.port_or_known_default() != pattern.port_or_known_default())
    {
        return false;
    }
    let prefix = pattern.path().trim_end_matches('/');
    let path_matches = url.path() == prefix || url.path().starts_with(&format!("{prefix}/"));
    path_matches
        && pattern
            .query()
            .is_none_or(|query| url.query() == Some(query))
}

fn site_match_len(site: &Site, url: &str) -> Option<usize> {
    site.pattern
        .iter()
        .chain(&site.patterns)
        .filter(|pattern| pattern_matches(pattern, url))
        .map(|pattern| pattern.len())
        .max()
}

pub fn resolve_site<'a>(
    url: &str,
    preset_name: Option<&str>,
    config: &'a Config,
) -> Option<(&'a String, &'a Site)> {
    if let Some(name) = preset_name {
        if let Some((k, site)) = config.sites.get_key_value(name) {
            return Some((k, site));
        }
        return None;
    }
    config
        .sites
        .iter()
        .filter_map(|(name, site)| site_match_len(site, url).map(|len| (name, site, len)))
        .max_by(|(a, _, al), (b, _, bl)| al.cmp(bl).then_with(|| b.cmp(a)))
        .map(|(name, site, _)| (name, site))
}

impl Config {
    /// Reject ambiguous automatic selection or an invalid explicit override.
    /// Other invalid profiles/tasks remain inspectable without blocking a URL.
    pub fn validate_selection(&self, name: Option<&str>) -> anyhow::Result<()> {
        if let Some(diagnostic) = self.diagnostics.iter().find(|diagnostic| {
            matches!(diagnostic.kind, LayerKind::Site | LayerKind::Preset)
                && (name.is_none()
                    || diagnostic.name.is_none()
                    || diagnostic.name.as_deref() == name)
        }) {
            anyhow::bail!("cannot select download configuration: {diagnostic}");
        }
        Ok(())
    }
}

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

/// Cached config entry, keyed by the config file path and a fingerprint of
/// layered inputs so that external edits/additions/removals invalidate it.
#[derive(Clone)]
struct CachedConfig {
    path: Option<std::path::PathBuf>,
    fingerprint: layers::Fingerprint,
    config: Arc<Config>,
}

fn config_cache() -> &'static Mutex<Option<CachedConfig>> {
    static CACHE: OnceLock<Mutex<Option<CachedConfig>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(None))
}

/// Whether the in-memory cache is active. In production it is always on; in
/// tests it defaults to off (so tests keep their isolated XDG dirs) but can be
/// enabled via [`set_cache_enabled_for_test`] to exercise invalidation.
static CACHE_ENABLED: AtomicBool = AtomicBool::new(!cfg!(test));

/// Clear the in-memory config cache (called after save/update and in tests).
pub fn clear_cache() {
    crate::i18n::clear_language_cache();
    if let Ok(mut g) = config_cache().lock() {
        *g = None;
    }
}

/// Force a reload: drop the cache and read from disk.
pub fn reload() -> anyhow::Result<Config> {
    clear_cache();
    load()
}

/// Enable/disable the cache from tests (no-op in release builds).
#[cfg(test)]
pub fn set_cache_enabled_for_test(enabled: bool) {
    CACHE_ENABLED.store(enabled, Ordering::Relaxed);
    clear_cache();
}

fn collect_layer_fingerprint(path: &std::path::Path, out: &mut layers::Fingerprint) {
    out.extend(layers::fingerprint(path));
}

fn config_layers_fingerprint() -> layers::Fingerprint {
    let mut out = Vec::new();
    if let Some(p) = config_path() {
        collect_layer_fingerprint(&p, &mut out);
    }
    for dir in [presets_dir(), sites_dir(), profiles_dir()]
        .into_iter()
        .flatten()
    {
        collect_layer_fingerprint(&dir, &mut out);
    }
    out
}

/// Load config from XDG `~/.config/scrapmf/config.toml` and presets from `presets/**/*.toml`.
///
/// The cache is keyed by the config file path and a fingerprint of layered
/// inputs: an external edit/add/remove invalidates it automatically.
pub fn load() -> anyhow::Result<Config> {
    let cache_on = CACHE_ENABLED.load(Ordering::Relaxed);
    let path = config_path();
    let current_fingerprint = config_layers_fingerprint();

    if cache_on
        && let Ok(guard) = config_cache().lock()
        && let Some(cached) = guard.as_ref()
        && cached.path == path
        && cached.fingerprint == current_fingerprint
    {
        return Ok((*cached.config).clone());
    }
    let cfg = load_inner()?;
    if cache_on && let Ok(mut guard) = config_cache().lock() {
        *guard = Some(CachedConfig {
            path,
            fingerprint: current_fingerprint,
            config: Arc::new(cfg.clone()),
        });
    }
    Ok(cfg)
}

fn load_inner() -> anyhow::Result<Config> {
    // One-time migration: inline [sites]/[presets]/[profiles] → separate files.
    // Retain the original source and fail closed if migration cannot preserve
    // every explicit setting.
    migrations::migrate_inline_config_to_files()
        .context("inline config migration failed; original configuration was retained")?;
    let Some(path) = config_path() else {
        return Ok(Config::default());
    };
    let mut cfg = if path.exists() {
        let s = std::fs::read_to_string(&path)
            .with_context(|| format!("read config {}", path.display()))?;
        let c: Config =
            toml::from_str(&s).map_err(|e| crate::error::ScrapmfError::ConfigParse {
                path: path.clone(),
                source: e,
            })?;
        // Validate extra_args early
        for (name, preset) in &c.presets {
            crate::application::scraper::validate_extra_args(&preset.extra_args)
                .with_context(|| format!("preset '{name}' extra_args"))?;
        }
        c
    } else {
        Config::default()
    };

    // Expand tilde for general output_dir for consistency (store expanded)
    // Keep original tilde in file, but in-memory expand for use
    // Do not mutate file, just in-memory
    // Layered presets: sites/persons/*.toml override inline (legacy)
    if let Some(dir) = presets_dir() {
        load_layered_presets(&mut cfg, &dir);
    }
    // New 3-layer: sites/ and profiles/ (user requested structure)
    if let Some(dir) = sites_dir() {
        load_layered_sites(&mut cfg, &dir);
    }
    if let Some(dir) = profiles_dir() {
        load_layered_profiles(&mut cfg, &dir);
    }

    layers::warn(&cfg.diagnostics);
    Ok(cfg)
}

fn load_layered_presets(cfg: &mut Config, dir: &Path) {
    let loaded = layers::load(dir, LayerKind::Preset, |preset: &Preset| {
        crate::application::scraper::validate_extra_args(&preset.extra_args)
    });
    cfg.presets.extend(loaded.entries);
    cfg.diagnostics.extend(loaded.diagnostics);
}

fn load_layered_sites(cfg: &mut Config, dir: &Path) {
    let loaded = layers::load(dir, LayerKind::Site, |site: &Site| {
        crate::application::scraper::validate_extra_args(&site.extra_args)
    });
    cfg.sites.extend(loaded.entries);
    cfg.diagnostics.extend(loaded.diagnostics);
}

/// Read every `tasks/*.toml`, keyed by filename stem.
///
/// Separate from [`load_layered_profiles`] on purpose: a malformed task must
/// not be able to take a profile down with it, and vice versa.
pub fn load_tasks() -> std::collections::HashMap<String, Task> {
    let loaded = load_tasks_with_diagnostics();
    layers::warn(&loaded.diagnostics);
    loaded.entries
}

pub fn load_tasks_with_diagnostics() -> LayerLoad<Task> {
    let mut loaded = tasks_dir().map_or_else(
        || LayerLoad {
            entries: Default::default(),
            diagnostics: Vec::new(),
        },
        |dir| layers::load(&dir, LayerKind::Task, |_: &Task| Ok(())),
    );
    for (name, task) in &mut loaded.entries {
        if task.task.is_none() {
            task.task = Some(name.clone());
        }
    }
    loaded
}

fn load_layered_profiles(cfg: &mut Config, dir: &Path) {
    let loaded = layers::load(dir, LayerKind::Profile, |_: &Profile| Ok(()));
    for (stem, mut profile) in loaded.entries {
        if profile.accounts.is_empty() && !profile.sites.is_empty() {
            for site in std::mem::take(&mut profile.sites) {
                profile.accounts.entry(site).or_default().push(Account {
                    username: None,
                    ..Default::default()
                });
            }
        }
        cfg.profiles.insert(stem, profile);
    }
    cfg.diagnostics.extend(loaded.diagnostics);
}

/// Resolve preset by explicit name or auto-match URL pattern.
pub fn resolve_preset(url: &str, preset_name: Option<&str>, config: &Config) -> Option<Preset> {
    if let Some(name) = preset_name {
        return config.presets.get(name).cloned();
    }
    // Auto-match by pattern contains. Sort by pattern length (longest first)
    // so the most specific preset wins, and tie-break by key for determinism
    // (HashMap iteration order is not stable across runs).
    let mut candidates: Vec<(&String, &Preset)> = config
        .presets
        .iter()
        .filter(|(_, preset)| {
            preset
                .pattern
                .as_ref()
                .is_some_and(|pat| pattern_matches(pat, url))
        })
        .collect();
    candidates.sort_by(|(ka, pa), (kb, pb)| {
        let la = pa.pattern.as_ref().map(|p| p.len()).unwrap_or(0);
        let lb = pb.pattern.as_ref().map(|p| p.len()).unwrap_or(0);
        lb.cmp(&la).then_with(|| ka.cmp(kb))
    });
    candidates.first().map(|(_, p)| (*p).clone())
}

/// Save config to XDG path with 0o600.
pub fn save(cfg: &Config) -> anyhow::Result<()> {
    let Some(path) = config_path() else {
        anyhow::bail!("cannot determine config path");
    };
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).context("create config dir")?;
        fs::restrict_perms(parent, true);
    }
    let fresh = toml::Value::try_from(cfg).context("serialize config")?;
    let mut document: toml::Value = if path.exists() {
        toml::from_str(&std::fs::read_to_string(&path)?)
            .context("refusing to overwrite malformed configuration")?
    } else {
        toml::Value::Table(toml::map::Map::new())
    };
    // Update known preferences without erasing extension keys or legacy inline
    // tables. Remove optional known keys too, so selecting None really clears them.
    for (section, keys) in [
        (
            "general",
            &[
                "output_dir",
                "archive",
                "cookies_from_browser",
                "language",
                "session_interval_seconds",
                "watch_max_concurrent",
                "watch_history_days",
            ][..],
        ),
        ("backend", &["gallery_dl_path", "auto_install_backends"][..]),
        (
            "plugins",
            &[
                "threads_disabled",
                "tiktok_disabled",
                "termux_scan_disabled",
            ][..],
        ),
    ] {
        let root = document
            .as_table_mut()
            .context("expected configuration table")?;
        let table = root
            .entry(section.to_string())
            .or_insert_with(|| toml::Value::Table(toml::map::Map::new()))
            .as_table_mut()
            .context("expected preference table")?;
        for key in keys {
            table.remove(*key);
        }
        if let Some(values) = fresh.get(section).and_then(toml::Value::as_table) {
            table.extend(values.clone());
        }
    }
    let content = toml::to_string_pretty(&document).context("serialize config")?;
    write_config_file(&path, &content)?;
    clear_cache();
    Ok(())
}

/// Load, mutate in place, and persist the main config.
pub fn update(f: impl FnOnce(&mut Config)) -> anyhow::Result<()> {
    let mut cfg = load().context("refusing to overwrite unreadable configuration")?;
    f(&mut cfg);
    save(&cfg)
}

/// Config file path (XDG)
pub fn config_path() -> Option<PathBuf> {
    dirs::config_dir().map(|p| p.join("scrapmf/config.toml"))
}

/// Presets directory
pub fn presets_dir() -> Option<PathBuf> {
    dirs::config_dir().map(|p| p.join("scrapmf/presets"))
}

pub fn presets_sites_dir() -> Option<PathBuf> {
    presets_dir().map(|p| p.join("sites"))
}

pub fn presets_persons_dir() -> Option<PathBuf> {
    presets_dir().map(|p| p.join("persons"))
}

pub fn expand_output_dir(path: &Path) -> PathBuf {
    expand_tilde(path)
}

/// One-time migration from the pre-rename XDG directories
/// (`scarpmf` -> `scrapmf`). Idempotent: if the new directory already exists,
/// the legacy one is left untouched; nothing is ever deleted.
pub fn migrate_legacy_dirs() {
    if let Some(cfg) = dirs::config_dir() {
        migrate_one(&cfg.join("scarpmf"), &cfg.join("scrapmf"));
    }
    if let Some(data) = dirs::data_dir() {
        migrate_one(&data.join("scarpmf"), &data.join("scrapmf"));
    }
}

fn migrate_one(old: &Path, new: &Path) {
    if !old.is_dir() || new.exists() {
        return;
    }
    match std::fs::rename(old, new) {
        Ok(()) => tracing::info!(
            from = %old.display(),
            to = %new.display(),
            "migrated legacy data directory to new app name"
        ),
        Err(e) => tracing::warn!(
            error = %e,
            from = %old.display(),
            to = %new.display(),
            "could not migrate legacy data directory"
        ),
    }
}

/// Ensure base config directories exist with 0o700 (idempotent).
pub fn ensure_config_dirs() -> anyhow::Result<()> {
    if let Some(base) = dirs::config_dir().map(|p| p.join("scrapmf")) {
        std::fs::create_dir_all(&base).context("create scrapmf config dir")?;
        crate::config::fs::restrict_perms(&base, true);
    }
    // tasks_dir() belongs here too: it is the only reason `tasks/*.toml` can be
    // written at all, since the atomic writer does not create parents.
    for d in [sites_dir(), profiles_dir(), tasks_dir()]
        .into_iter()
        .flatten()
    {
        std::fs::create_dir_all(&d).with_context(|| format!("create {}", d.display()))?;
        crate::config::fs::restrict_perms(&d, true);
    }
    Ok(())
}

/// Ensure ~/.config/scrapmf/config.toml exists with 0o600 (no clobber).
pub fn ensure_default_config() -> anyhow::Result<()> {
    let Some(path) = config_path() else {
        return Ok(());
    };
    if path.exists() {
        // Migrate old default output_dir that resolves to $HOME (e.g. "~", "~/", "/home/tester")
        // to "~/scrapmf" — writing directly to $HOME would pollute it.
        if let Ok(s) = std::fs::read_to_string(&path)
            && let Ok(cfg) = toml::from_str::<crate::config::Config>(&s)
        {
            let expanded = expand_tilde(&cfg.general.output_dir);
            if let Some(home) = dirs::home_dir()
                && (expanded == home
                    || s.contains("output_dir = \"~\"")
                        && !s.contains("output_dir = \"~/scrapmf\""))
            {
                // Preserve everything except the offending output_dir: only
                // `general.output_dir` changes, so presets/profiles/sites that
                // still live inline are not wiped by the migration.
                // Preserve inline tables and unknown keys: Config deliberately
                // skips serializing layered settings.
                let mut document: toml::Value = toml::from_str(&s)?;
                document["general"]["output_dir"] = toml::Value::String("~/scrapmf".into());
                if let Ok(body) = toml::to_string_pretty(&document) {
                    let header = r#"# scrapmf — main config
# XDG: ~/.config/scrapmf/config.toml (0o600, dir 0o700)
# This file is the global defaults. Site and profile files override it.
#
# [general]
#   output_dir = "~/scrapmf"                    # base output dir (HOME/scrapmf; CLI --output overrides; tilde ~/ expanded)
#   archive = true                              # download archive (dedup per-account)
# See: sites/*.toml for per-site options

"#;
                    let content = format!("{header}{body}");
                    match write_config_file(&path, &content) {
                        Ok(()) => tracing::info!(
                            path = %path.display(),
                            "migrated output_dir that resolved to $HOME -> \"~/scrapmf\""
                        ),
                        Err(e) => tracing::warn!(
                            path = %path.display(),
                            error = %e,
                            "could not migrate output_dir"
                        ),
                    }
                }
            }
        }
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).context("create config parent")?;
        crate::config::fs::restrict_perms(parent, true);
    }
    let cfg = Config::default();
    let body = toml::to_string_pretty(&cfg).context("serialize default config")?;
    let header = r#"# scrapmf — main config
# XDG: ~/.config/scrapmf/config.toml (0o600, dir 0o700)
# This file is the global defaults. Site and profile files override it.
#
# [general]
#   output_dir = "~/scrapmf"                    # base output dir (HOME/scrapmf; CLI --output overrides; tilde ~/ expanded)
#   archive = true                              # download archive (dedup per-account)
# See: sites/*.toml for per-site options

"#;
    let content = format!("{header}{body}");
    write_config_file(&path, &content)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod legacy_migration_tests {
    use super::migrate_one;
    use std::path::Path;
    use tempfile::TempDir;

    #[test]
    fn migrates_legacy_dir_when_new_missing() {
        let base = TempDir::new().expect("tempdir");
        let old = base.path().join("scarpmf");
        let new = base.path().join("scrapmf");
        std::fs::create_dir_all(old.join("sites")).expect("seed");
        std::fs::write(old.join("config.toml"), "x = 1").expect("seed file");

        migrate_one(&old, &new);

        assert!(!old.exists(), "legacy dir should be moved, not copied");
        assert!(new.join("config.toml").is_file());
        assert!(new.join("sites").is_dir());
    }

    #[test]
    fn no_touch_when_new_already_exists() {
        let base = TempDir::new().expect("tempdir");
        let old = base.path().join("scarpmf");
        let new = base.path().join("scrapmf");
        std::fs::create_dir_all(&old).expect("seed old");
        std::fs::write(old.join("old.toml"), "o").expect("seed");
        std::fs::create_dir_all(&new).expect("seed new");
        std::fs::write(new.join("new.toml"), "n").expect("seed");

        migrate_one(&old, &new);

        // Both survive untouched
        assert!(old.exists());
        assert!(Path::new(&new).join("new.toml").is_file());
        assert!(!Path::new(&new).join("old.toml").exists());
    }

    #[test]
    fn no_op_when_nothing_exists() {
        let base = TempDir::new().expect("tempdir");
        migrate_one(&base.path().join("ghost"), &base.path().join("target"));
        assert!(!base.path().join("target").exists());
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod cache_tests {
    use super::*;

    /// RAII guard that restores the config file on drop.
    struct Restore {
        path: std::path::PathBuf,
        original: Option<String>,
    }
    impl Drop for Restore {
        fn drop(&mut self) {
            if let Some(s) = &self.original {
                let _ = std::fs::write(&self.path, s);
            }
            clear_cache();
            set_cache_enabled_for_test(false);
        }
    }

    #[test]
    fn cache_returns_stale_until_mtime_changes() {
        set_cache_enabled_for_test(true);
        clear_cache();

        let path = match config_path() {
            Some(p) => p,
            None => return,
        };
        // Ensure the file exists.
        if !path.exists() {
            let _ = ensure_default_config();
        }
        let original = std::fs::read_to_string(&path).ok();
        let _guard = Restore {
            path: path.clone(),
            original: original.clone(),
        };

        // First load populates the cache.
        let first = load().expect("load");
        // Second load with unchanged file must hit the cache (same value).
        let second = load().expect("load");
        assert_eq!(first.general.output_dir, second.general.output_dir);

        // Externally modify the file: change output_dir. mtime should change.
        let mut cfg = first.clone();
        cfg.general.output_dir = std::path::PathBuf::from("/tmp/scrapmf-cache-test");
        let body = toml::to_string_pretty(&cfg).expect("serialize");
        // Sleep to ensure mtime granularity differs on coarse FS.
        std::thread::sleep(std::time::Duration::from_millis(1100));
        std::fs::write(&path, body).expect("write");
        // Do NOT clear_cache: rely on mtime invalidation.
        let after = load().expect("load after edit");
        assert_eq!(
            after.general.output_dir,
            std::path::PathBuf::from("/tmp/scrapmf-cache-test")
        );
    }

    #[test]
    fn reload_drops_cache() {
        set_cache_enabled_for_test(true);
        clear_cache();
        let _ = load();
        // reload should not panic and should return Ok.
        let r = reload();
        assert!(r.is_ok());
        clear_cache();
        set_cache_enabled_for_test(false);
    }
}
