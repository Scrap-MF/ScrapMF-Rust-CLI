//! Directory-template transformations shared by all account planners.
pub const IDENTITY_SEGMENTS: &[&str] = &["{category}", "{username}", "{user}", "{user[name]}"];

pub fn is_identity_segment(value: &str) -> bool {
    IDENTITY_SEGMENTS.contains(&value)
}

pub fn flatten_for_quick(value: &mut toml::Value, root: &str) {
    match value {
        toml::Value::Array(items) => {
            let original = items.clone();
            items.retain(|item| item.as_str().is_none_or(|s| !is_identity_segment(s)));
            if items.is_empty() {
                *items = original;
                return;
            }
            for item in items {
                if matches!(item.as_str(), Some("{scrapmf_root}" | "{scarpmf_root}")) {
                    *item = toml::Value::String(root.into());
                }
            }
        }
        toml::Value::Table(table) => {
            for (_, child) in table.iter_mut() {
                flatten_for_quick(child, root);
            }
        }
        _ => {}
    }
}

pub fn flatten_quick_dirs(directories: Vec<String>, root: &str) -> Vec<String> {
    let mut value = toml::Value::Array(directories.into_iter().map(toml::Value::String).collect());
    flatten_for_quick(&mut value, root);
    match value {
        toml::Value::Array(items) => items
            .into_iter()
            .map(|item| item.as_str().unwrap_or_default().to_string())
            .collect(),
        _ => Vec::new(),
    }
}

pub(super) fn task_prefix_segment(segment: &str) -> bool {
    is_identity_segment(segment) || matches!(segment, "{scrapmf_root}" | "{scarpmf_root}")
}

/// A task owns the first three directories; site templates still control
/// everything below them (including conditional and dated directories).
pub(super) fn task_directory(value: &mut toml::Value, prefix: &[String; 3]) {
    match value {
        toml::Value::Table(branches) => {
            for (_, directory) in branches.iter_mut() {
                task_directory(directory, prefix);
            }
        }
        toml::Value::Array(parts) => {
            parts.retain(|part| !part.as_str().is_some_and(task_prefix_segment));
            parts.splice(0..0, prefix.iter().cloned().map(toml::Value::String));
        }
        _ => {}
    }
}

pub fn apply_quick_override(
    options: &mut std::collections::HashMap<String, toml::Value>,
    directory: &mut Option<Vec<String>>,
    site: &str,
    override_dirs: Option<Vec<String>>,
    extra: Vec<(String, String)>,
) {
    if site == "twitter" {
        let media = options
            .entry("twitter:media".into())
            .or_insert_with(|| toml::Value::Table(toml::map::Map::new()));
        if let toml::Value::Table(table) = media {
            if let Some(dirs) = override_dirs {
                table.insert(
                    "directory".into(),
                    toml::Value::Array(dirs.into_iter().map(toml::Value::String).collect()),
                );
            }
            for (key, value) in extra {
                table.insert(key, toml::Value::String(value));
            }
        }
    } else {
        *directory = override_dirs;
        if !extra.is_empty() {
            tracing::warn!(site, "quick-scrape extra options are twitter-only; dropped");
        }
    }
}
