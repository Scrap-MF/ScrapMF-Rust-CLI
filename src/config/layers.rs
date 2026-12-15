//! Bounded layer discovery and diagnostics without logging file contents.
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde::de::DeserializeOwned;

const MAX_DEPTH: usize = 32;
const MAX_ENTRIES: usize = 4096;
const MAX_LAYER_BYTES: u64 = 1024 * 1024;

pub(super) type Fingerprint = Vec<(
    PathBuf,
    Option<SystemTime>,
    Option<u64>,
    Option<std::fs::Permissions>,
)>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LayerKind {
    Preset,
    Site,
    Profile,
    Task,
}

/// A rejected layer. Messages never contain the TOML source or argument values.
#[derive(Debug, Clone, serde::Serialize)]
pub struct LayerDiagnostic {
    pub kind: LayerKind,
    #[serde(serialize_with = "serialize_path")]
    pub path: PathBuf,
    pub name: Option<String>,
    pub message: String,
}

fn serialize_path<S: serde::Serializer>(path: &Path, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(&path.to_string_lossy())
}

impl std::fmt::Display for LayerDiagnostic {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.path.display(), self.message)
    }
}

pub struct LayerLoad<T> {
    pub entries: HashMap<String, T>,
    pub diagnostics: Vec<LayerDiagnostic>,
}

struct Snapshot {
    files: Vec<PathBuf>,
    fingerprint: Fingerprint,
    diagnostics: Vec<LayerDiagnostic>,
}

impl Snapshot {
    fn reject(&mut self, kind: LayerKind, path: &Path, message: impl Into<String>) {
        // Inspection/read failures must invalidate a previously healthy cache
        // even if a directory's mtime and length did not change.
        self.fingerprint
            .push((path.to_path_buf(), None, None, None));
        self.diagnostics.push(LayerDiagnostic {
            kind,
            path: path.to_path_buf(),
            name: None,
            message: message.into(),
        });
    }
}

fn snapshot(root: &Path, kind: LayerKind, directory: bool) -> Snapshot {
    let mut out = Snapshot {
        files: Vec::new(),
        fingerprint: Vec::new(),
        diagnostics: Vec::new(),
    };
    let mut pending = vec![(root.to_path_buf(), 0)];
    while let Some((path, depth)) = pending.pop() {
        let metadata = std::fs::metadata(&path);
        let (mtime, len) = metadata.as_ref().map_or((None, None), |meta| {
            (meta.modified().ok(), Some(meta.len()))
        });
        let permissions = metadata.as_ref().ok().map(|meta| meta.permissions());
        out.fingerprint
            .push((path.clone(), mtime, len, permissions));
        let metadata = match metadata {
            Ok(metadata) => metadata,
            Err(error)
                if depth == 0
                    && error.kind() == std::io::ErrorKind::NotFound
                    && std::fs::symlink_metadata(&path).is_err() =>
            {
                continue;
            }
            Err(error) => {
                out.reject(kind, &path, format!("cannot inspect layer: {error}"));
                continue;
            }
        };
        if depth > MAX_DEPTH {
            out.reject(kind, &path, "configuration directory depth limit exceeded");
            continue;
        }
        if depth == 0 && directory && !metadata.is_dir() {
            out.reject(kind, &path, "expected a configuration directory");
            continue;
        }
        if metadata.is_dir() {
            if depth > 0 && path.extension().is_some_and(|ext| ext == "toml") {
                out.reject(kind, &path, "expected a TOML file, found a directory");
                continue;
            }
            // Allow a symlink for the configured root, but never follow nested
            // directory symlinks into an ancestor or another configuration tree.
            if depth > 0
                && std::fs::symlink_metadata(&path).is_ok_and(|meta| meta.file_type().is_symlink())
            {
                out.reject(kind, &path, "directory symlink is not followed");
                continue;
            }
            let entries = match std::fs::read_dir(&path) {
                Ok(entries) => entries,
                Err(error) => {
                    out.reject(kind, &path, format!("cannot read layer directory: {error}"));
                    continue;
                }
            };
            let mut children = Vec::new();
            for entry in entries {
                if out.fingerprint.len() + pending.len() + children.len() >= MAX_ENTRIES {
                    out.reject(kind, root, "configuration entry limit exceeded");
                    return out;
                }
                match entry {
                    Ok(entry) => children.push((entry.path(), depth + 1)),
                    Err(error) => out.reject(kind, &path, format!("cannot list layer: {error}")),
                }
            }
            children.sort_by(|a, b| b.0.cmp(&a.0));
            pending.extend(children);
        } else if path.extension().is_some_and(|ext| ext == "toml") {
            if !metadata.is_file() {
                out.reject(kind, &path, "expected a regular TOML file");
            } else if metadata.len() > MAX_LAYER_BYTES {
                out.reject(
                    kind,
                    &path,
                    "configuration file size limit exceeded (1 MiB)",
                );
            } else {
                out.files.push(path);
            }
        }
    }
    out.fingerprint.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

pub(super) fn fingerprint(path: &Path) -> Fingerprint {
    // Discovery is identical to loading, including its bounds and link policy.
    snapshot(path, LayerKind::Site, path.extension().is_none()).fingerprint
}

pub(crate) fn parse_error(error: &toml::de::Error, content: &str) -> String {
    let offset = error.span().map_or(0, |span| span.start).min(content.len());
    let prefix = &content.as_bytes()[..offset];
    let line = prefix.iter().filter(|byte| **byte == b'\n').count() + 1;
    let column = prefix
        .iter()
        .rposition(|byte| *byte == b'\n')
        .map_or(offset + 1, |newline| offset - newline);
    format!("invalid TOML or field type at line {line}, column {column}")
}

pub(super) fn load<T: DeserializeOwned>(
    root: &Path,
    kind: LayerKind,
    validate: impl Fn(&T) -> anyhow::Result<()>,
) -> LayerLoad<T> {
    let snapshot = snapshot(root, kind, true);
    let mut loaded = LayerLoad {
        entries: HashMap::new(),
        diagnostics: snapshot.diagnostics,
    };
    let priority = |path: &Path| {
        if kind != LayerKind::Preset {
            return 0;
        }
        let relative = path.strip_prefix(root).unwrap_or(path);
        if relative.starts_with("persons") {
            2
        } else if relative.starts_with("sites") {
            1
        } else {
            0
        }
    };
    let mut files = snapshot.files;
    files.sort_by(|a, b| priority(a).cmp(&priority(b)).then_with(|| a.cmp(b)));
    let mut seen = HashMap::new();
    for path in files {
        let Some(name) = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .map(str::to_owned)
        else {
            loaded.diagnostics.push(LayerDiagnostic {
                kind,
                path,
                name: None,
                message: "layer filename is not valid UTF-8".into(),
            });
            continue;
        };
        let tier = priority(&path);
        let value = (|| -> Result<T, String> {
            if seen.insert(name.clone(), tier) == Some(tier) {
                return Err("duplicate layer name at the same priority".into());
            }
            let content = std::fs::read_to_string(&path)
                .map_err(|error| format!("cannot read layer: {error}"))?;
            let value = toml::from_str(&content).map_err(|error| parse_error(&error, &content))?;
            validate(&value)
                .map_err(|_| "invalid extra_args: unsupported flag or value".to_string())?;
            Ok(value)
        })();
        match value {
            Ok(value) => {
                loaded.entries.insert(name, value);
            }
            Err(message) => {
                // An invalid override must not expose a lower-priority identity.
                loaded.entries.remove(&name);
                loaded.diagnostics.push(LayerDiagnostic {
                    kind,
                    path,
                    name: Some(name),
                    message,
                });
            }
        }
    }
    loaded
}

pub(super) fn warn(diagnostics: &[LayerDiagnostic]) {
    for diagnostic in diagnostics {
        tracing::warn!(path = %diagnostic.path.display(), reason = %diagnostic.message, "configuration layer rejected");
    }
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;
    use crate::config::{Preset, Site, Task};

    fn write(root: &Path, name: &str, text: &str) {
        let path = root.join(name);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        std::fs::write(path, text).expect("fixture");
    }

    #[test]
    fn invalid_layers_keep_valid_neighbors_and_redact_source_values() {
        let root = tempfile::tempdir().expect("tempdir");
        write(root.path(), "good.toml", "site = 'example'\n");
        write(
            root.path(),
            "broken.toml",
            "rate_limit = 'synthetic-secret'\n",
        );
        let loaded = load::<Site>(root.path(), LayerKind::Site, |_| Ok(()));
        assert!(loaded.entries.contains_key("good"));
        assert!(!loaded.entries.contains_key("broken"));
        assert_eq!(loaded.diagnostics.len(), 1);
        let diagnostic = &loaded.diagnostics[0];
        assert_eq!(diagnostic.name.as_deref(), Some("broken"));
        assert!(diagnostic.message.contains("line"));
        assert!(!diagnostic.to_string().contains("synthetic-secret"));
    }

    #[test]
    fn preset_priorities_preserve_legacy_overrides() {
        let root = tempfile::tempdir().expect("tempdir");
        write(root.path(), "person.toml", "pattern = 'root.invalid'\n");
        write(
            root.path(),
            "sites/person.toml",
            "pattern = 'site.invalid'\n",
        );
        write(
            root.path(),
            "persons/person.toml",
            "pattern = 'person.invalid'\n",
        );
        let loaded = load::<Preset>(root.path(), LayerKind::Preset, |_| Ok(()));
        assert!(loaded.diagnostics.is_empty());
        assert_eq!(
            loaded.entries["person"].pattern.as_deref(),
            Some("person.invalid")
        );
    }

    #[test]
    fn invalid_override_does_not_expose_the_lower_priority_entry() {
        let root = tempfile::tempdir().expect("tempdir");
        write(root.path(), "person.toml", "pattern = 'root.invalid'\n");
        write(root.path(), "persons/person.toml", "pattern = [\n");
        let loaded = load::<Preset>(root.path(), LayerKind::Preset, |_| Ok(()));
        assert!(!loaded.entries.contains_key("person"));
        assert_eq!(loaded.diagnostics.len(), 1);
    }

    #[test]
    fn same_priority_duplicate_names_are_rejected_deterministically() {
        let root = tempfile::tempdir().expect("tempdir");
        write(root.path(), "a/person.toml", "site = 'first'\n");
        write(root.path(), "b/person.toml", "site = 'second'\n");
        let loaded = load::<Site>(root.path(), LayerKind::Site, |_| Ok(()));
        assert!(!loaded.entries.contains_key("person"));
        assert!(loaded.diagnostics[0].message.contains("duplicate"));
    }

    #[test]
    fn malformed_task_does_not_hide_a_valid_task() {
        let root = tempfile::tempdir().expect("tempdir");
        write(root.path(), "valid.toml", "task = 'valid'\n");
        write(root.path(), "broken.toml", "accounts = [\n");
        let loaded = load::<Task>(root.path(), LayerKind::Task, |_| Ok(()));
        assert!(loaded.entries.contains_key("valid"));
        assert_eq!(loaded.diagnostics[0].name.as_deref(), Some("broken"));
    }

    #[test]
    fn traversal_and_file_size_limits_are_diagnosed() {
        let root = tempfile::tempdir().expect("tempdir");
        let mut deep = root.path().to_path_buf();
        for _ in 0..MAX_DEPTH + 2 {
            deep.push("nested");
        }
        std::fs::create_dir_all(deep).expect("deep fixture");
        let large = std::fs::File::create(root.path().join("large.toml")).expect("large file");
        large.set_len(MAX_LAYER_BYTES + 1).expect("sparse fixture");
        let loaded = load::<Site>(root.path(), LayerKind::Site, |_| Ok(()));
        assert!(loaded.entries.is_empty());
        assert!(
            loaded
                .diagnostics
                .iter()
                .any(|d| d.message.contains("depth"))
        );
        assert!(
            loaded
                .diagnostics
                .iter()
                .any(|d| d.message.contains("size"))
        );
    }

    #[test]
    fn non_utf8_contents_and_wrong_directory_types_are_reported() {
        let root = tempfile::tempdir().expect("tempdir");
        std::fs::write(root.path().join("unreadable.toml"), [0xff]).expect("fixture");
        let loaded = load::<Site>(root.path(), LayerKind::Site, |_| Ok(()));
        assert!(loaded.entries.is_empty());
        assert!(loaded.diagnostics[0].message.contains("cannot read"));
        let loaded = load::<Site>(
            &root.path().join("unreadable.toml"),
            LayerKind::Site,
            |_| Ok(()),
        );
        assert!(loaded.diagnostics[0].message.contains("directory"));
    }

    #[test]
    fn entry_budget_stops_discovery_without_loading_partial_defaults() {
        let root = tempfile::tempdir().expect("tempdir");
        for i in 0..MAX_ENTRIES + 1 {
            std::fs::File::create(root.path().join(format!("{i}.toml"))).expect("fixture");
        }
        let loaded = load::<Site>(root.path(), LayerKind::Site, |_| Ok(()));
        assert!(loaded.entries.is_empty());
        assert!(
            loaded
                .diagnostics
                .iter()
                .any(|d| d.message.contains("entry limit"))
        );
    }
}
