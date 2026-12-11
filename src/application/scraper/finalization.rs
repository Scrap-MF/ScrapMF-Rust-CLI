//! Commit completed items even if the provider later failed or was cancelled.
use std::collections::HashSet;
use std::path::{Path, PathBuf};

use anyhow::Context;

pub(super) fn persist_archive(
    entries: &Path,
    store: &Path,
    known: &HashSet<String>,
    plugin_ledger: Option<&str>,
) -> anyhow::Result<usize> {
    let drained = if let Some(category) = plugin_ledger {
        crate::application::threads_archive::drain(category, store).map_err(anyhow::Error::from)
    } else {
        crate::application::archive::drain_cache(store)
    };
    let count = drained.and_then(|all| {
        crate::application::archive::append_entries(entries, known, all)
            .map_err(anyhow::Error::from)
    })?;
    tracing::debug!(new_entries = count, "download archive finalized");
    Ok(count)
}

/// Preserve all SQLite files, including journal sidecars, after a failed merge.
/// If managed storage is also unavailable, retain the original private directory.
pub(super) fn preserve_work(work: tempfile::TempDir, entries: &Path) -> PathBuf {
    match copy_recovery(work.path(), entries) {
        Ok(path) => path,
        Err(error) => {
            let path = work.keep();
            tracing::error!(
                error = %error,
                recovery = %path.display(),
                "managed archive recovery unavailable; retained original working directory"
            );
            path
        }
    }
}

fn copy_recovery(source: &Path, entries: &Path) -> anyhow::Result<PathBuf> {
    let base = dirs::data_dir()
        .context("cannot determine archive recovery directory")?
        .join("scrapmf/recovery/archive");
    std::fs::create_dir_all(&base)?;
    crate::config::restrict_perms(&base, true);
    let destination = tempfile::Builder::new().prefix("run-").tempdir_in(&base)?;
    for entry in std::fs::read_dir(source)? {
        let entry = entry?;
        anyhow::ensure!(
            entry.file_type()?.is_file(),
            "unexpected archive working entry"
        );
        let target = destination.path().join(entry.file_name());
        std::fs::copy(entry.path(), &target)?;
        crate::config::restrict_perms(&target, false);
        std::fs::OpenOptions::new()
            .write(true)
            .open(&target)?
            .sync_all()?;
    }
    let manifest = destination.path().join("destination.txt");
    std::fs::write(&manifest, entries.as_os_str().to_string_lossy().as_bytes())?;
    crate::config::restrict_perms(&manifest, false);
    std::fs::OpenOptions::new()
        .write(true)
        .open(manifest)?
        .sync_all()?;
    Ok(destination.keep())
}
