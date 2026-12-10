//! Owner-only cookie-profile storage, independent of browser/keyring capture.
use super::{StoredCookie, parse_netscape};
use std::path::{Path, PathBuf};

pub const AUTO_PROFILE_PREFIX: &str = "scrapmf-auto-";

pub fn cookies_dir() -> Option<PathBuf> {
    crate::config::config_path().and_then(|path| path.parent().map(|parent| parent.join("cookies")))
}

pub(super) fn sanitize_name(name: &str) -> String {
    crate::util::sanitize_component(name.trim(), 48, "unnamed")
}

pub fn profile_path(name: &str) -> Option<PathBuf> {
    cookies_dir().map(|dir| dir.join(format!("{}.txt", sanitize_name(name))))
}

pub fn list_profiles() -> Vec<String> {
    let Some(dir) = cookies_dir() else {
        return Vec::new();
    };
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut names: Vec<_> = entries
        .flatten()
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "txt"))
        .filter_map(|entry| {
            entry
                .path()
                .file_stem()
                .and_then(|stem| stem.to_str().map(str::to_owned))
        })
        .filter(|name| !name.starts_with(AUTO_PROFILE_PREFIX))
        .collect();
    names.sort();
    names
}

pub fn load_profile(name: &str) -> Result<Vec<StoredCookie>, String> {
    let path = profile_path(name).ok_or("cannot resolve cookies dir")?;
    let content = std::fs::read_to_string(&path)
        .map_err(|error| format!("cannot read cookie profile '{}': {error}", path.display()))?;
    parse_netscape(&content)
}

pub fn save_profile(name: &str, content: &str) -> Result<PathBuf, String> {
    parse_netscape(content)?;
    let dir = cookies_dir().ok_or("cannot resolve cookies dir")?;
    std::fs::create_dir_all(&dir).map_err(|error| format!("create cookies dir: {error}"))?;
    crate::config::restrict_perms(&dir, true);
    let path = profile_path(name).ok_or("invalid profile name")?;
    crate::config::write_config_file(&path, content)
        .map_err(|error| format!("write profile: {error}"))?;
    Ok(path)
}

pub fn delete_profile(name: &str) -> Result<bool, String> {
    delete_profile_at(&profile_path(name).ok_or("invalid profile name")?)
}

pub(super) fn delete_profile_at(path: &Path) -> Result<bool, String> {
    if path.exists() {
        std::fs::remove_file(path).map_err(|error| format!("delete profile: {error}"))?;
        Ok(true)
    } else {
        Ok(false)
    }
}
