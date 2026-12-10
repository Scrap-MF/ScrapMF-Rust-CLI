//! Commit completed items even if the provider later failed or was cancelled.
use std::collections::HashSet;
use std::path::Path;

pub(super) fn persist_archive(
    entries: &Path,
    store: &Path,
    known: &HashSet<String>,
    plugin_ledger: bool,
) {
    let drained = if plugin_ledger {
        crate::application::threads_archive::drain(store).map_err(anyhow::Error::from)
    } else {
        crate::application::archive::drain_cache(store)
    };
    match drained.and_then(|all| {
        crate::application::archive::append_entries(entries, known, all)
            .map_err(anyhow::Error::from)
    }) {
        Ok(count) => tracing::debug!(new_entries = count, "download archive finalized"),
        Err(error) => tracing::warn!(error = %error, "could not finalize download archive"),
    }
}
