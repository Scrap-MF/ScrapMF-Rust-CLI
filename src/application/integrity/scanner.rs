//! Filesystem traversal and run-level aggregation, independent of MP4 parsing.
use super::{IntegrityIssue, check_file};
use std::path::{Path, PathBuf};

/// Do not follow directory symlinks: scans stay inside the output tree and
/// cannot loop through a link to an ancestor.
pub fn scan_partials(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(dir) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                pending.push(path);
            } else if path.extension().is_some_and(|ext| ext == "part") {
                found.push(path);
            }
        }
    }
    found.sort();
    found
}

pub fn verify_run(
    reported_paths: &[String],
    output_dir: Option<&Path>,
) -> (usize, Vec<(PathBuf, IntegrityIssue)>) {
    let mut issues = Vec::new();
    let mut checked = 0;
    for line in reported_paths {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        checked += 1;
        let path = Path::new(line);
        if let Some(issue) = check_file(path) {
            issues.push((path.to_path_buf(), issue));
        }
    }
    if let Some(dir) = output_dir {
        for partial in scan_partials(dir) {
            if !issues.iter().any(|(path, _)| *path == partial) {
                issues.push((partial, IntegrityIssue::PartialFile));
            }
        }
    }
    issues.sort_by(|a, b| a.0.cmp(&b.0));
    (checked, issues)
}

#[cfg(all(test, unix))]
#[allow(clippy::expect_used)]
mod tests {
    #[test]
    fn does_not_scan_symlinked_directories() {
        let dir = tempfile::tempdir().expect("tempdir");
        let outside = tempfile::tempdir().expect("tempdir");
        std::fs::write(outside.path().join("not-ours.part"), "partial").expect("write");
        std::os::unix::fs::symlink(outside.path(), dir.path().join("outside")).expect("link");
        std::os::unix::fs::symlink(dir.path(), dir.path().join("loop")).expect("link");
        assert!(super::scan_partials(dir.path()).is_empty());
    }
}
