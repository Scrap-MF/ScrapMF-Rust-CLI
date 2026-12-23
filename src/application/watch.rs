//! Recurring downloads. Only the scheduler owns running cycles; the shared
//! scraper coordinates individual sessions with other ScrapMF processes.
mod cycle;
mod notifications;
mod scheduler;
mod sources;
mod storage;
pub use scheduler::run;
use sources::prepare;
pub(crate) use sources::preview;
pub use storage::{archived_history, history, list, open, prune, remove, set_enabled};
pub mod service;
use crate::config::{self, Task};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, params};
fn directory() -> Result<std::path::PathBuf> {
    let path = config::config_path()
        .context("missing config directory")?
        .with_file_name("watch");
    std::fs::create_dir_all(&path)?;
    config::restrict_perms(&path, true);
    Ok(path)
}

pub(crate) const NAME_LIMIT: usize = 64;

pub(crate) fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.trim() == name
        && name.chars().count() <= NAME_LIMIT
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_'))
}

fn valid_source(id: &str) -> bool {
    // Existing sources may predate the monitor character limit.
    valid_name(id)
        || (!id.is_empty()
            && id.len() <= 128
            && id
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_')))
}

pub(crate) fn custom_source(name: &str) -> String {
    // Leave room for .toml on filesystems with a 255-byte component limit.
    if name.len() > 250 {
        use sha2::{Digest, Sha256};
        format!("custom:{:x}", Sha256::digest(name.as_bytes()))
    } else {
        format!("custom:{name}")
    }
}

pub(crate) fn custom_sources() -> Result<Vec<String>> {
    let mut sources = Vec::new();
    for entry in std::fs::read_dir(directory()?)? {
        let entry = entry?;
        let path = entry.path();
        if entry.file_type()?.is_file()
            && path.extension().is_some_and(|ext| ext == "toml")
            && let Some(id) = path
                .file_stem()
                .and_then(|s| s.to_str())
                .filter(|id| valid_source(id))
        {
            sources.push(format!("custom:{id}"));
        }
    }
    sources.sort();
    Ok(sources)
}

pub(crate) struct CustomDraft {
    pub task: Task,
    source: String,
    original: String,
    path: std::path::PathBuf,
}

impl CustomDraft {
    pub fn load(source: &str) -> Result<Self> {
        let id = source
            .strip_prefix("custom:")
            .filter(|id| valid_source(id))
            .context("invalid custom source")?;
        let path = directory()?.join(format!("{id}.toml"));
        let original = std::fs::read_to_string(&path)?;
        let mut task: Task = toml::from_str(&original)?;
        task.task = Some(id.to_owned());
        Ok(Self {
            task,
            source: source.to_owned(),
            original,
            path,
        })
    }

    pub fn save(&self, db: &Connection, name: &str) -> Result<()> {
        use std::io::Write;
        preview(&self.source, &[], Some(&self.task))?;
        let tx =
            rusqlite::Transaction::new_unchecked(db, rusqlite::TransactionBehavior::Immediate)?;
        let exclusive: bool = tx.query_row(
            "SELECT count(*)=1 AND count(CASE WHEN name=?1 AND started IS NULL THEN 1 END)=1
            FROM monitors WHERE source=?2",
            params![name, self.source],
            |r| r.get(0),
        )?;
        ensure!(exclusive, "{}", crate::i18n::t("watch_source_busy"));
        ensure!(
            !self.path.is_symlink() && std::fs::read_to_string(&self.path)? == self.original,
            "{}",
            crate::i18n::t("watch_source_changed")
        );
        let mut tmp = tempfile::NamedTempFile::new_in(directory()?)?;
        tmp.write_all(toml::to_string_pretty(&self.task)?.as_bytes())?;
        tmp.persist(&self.path)?;
        tx.commit()?;
        Ok(())
    }
}

/// Only these fixed descriptions may cross from preparation errors into
/// persistent history. Parser errors can contain source text or paths.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
struct CycleFailure(&'static str);

pub fn add(
    db: &Connection,
    name: &str,
    source: &str,
    every: u32,
    kinds: &[String],
    notify: bool,
) -> Result<()> {
    create(
        db,
        name,
        source,
        every,
        kinds,
        if notify {
            Notification::All
        } else {
            Notification::Off
        },
        None,
    )
}

// Keep the original SQLite boolean values for existing installations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Notification {
    Off = 0,
    All = 1,
    Content = 2,
    Errors = 3,
    Changes = 4,
}

impl Notification {
    pub fn from_code(code: u8) -> Self {
        match code {
            1 => Self::All,
            2 => Self::Content,
            3 => Self::Errors,
            4 => Self::Changes,
            _ => Self::Off,
        }
    }
    fn accepts(self, files: usize, status: &str) -> bool {
        let error = matches!(status, "failed" | "partial" | "error");
        match self {
            Self::Off => false,
            Self::All => true,
            Self::Content => files > 0,
            Self::Errors => error,
            Self::Changes => files > 0 || error,
        }
    }
}

pub(crate) fn create(
    db: &Connection,
    name: &str,
    source: &str,
    every: u32,
    kinds: &[String],
    notify: Notification,
    custom: Option<&Task>,
) -> Result<()> {
    use std::io::Write;
    ensure!(valid_name(name), "{}", crate::i18n::t("watch_name_help"));
    preview(source, kinds, custom)?;
    let tx = db.unchecked_transaction()?;
    tx.execute(
        "INSERT INTO monitors(name, source, interval_s, kinds, notify) VALUES (?,?,?,?,?)",
        params![name, source, every, kinds.join(","), notify as u8],
    )?;
    // Publish a private task only on confirmation. Never overwrite an
    // existing custom source, including one referenced by another monitor.
    let mut created = None;
    if let Some(task) = custom {
        ensure!(source == custom_source(name), "invalid custom source");
        let dir = directory()?;
        let path = dir.join(format!("{}.toml", &source["custom:".len()..]));
        let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
        tmp.write_all(toml::to_string_pretty(task)?.as_bytes())?;
        tmp.persist_noclobber(&path)
            .context(crate::i18n::t("watch_custom_conflict"))?;
        created = Some(path);
    }
    if let Err(error) = tx.commit() {
        if let Some(path) = created {
            let _ = std::fs::remove_file(path);
        }
        return Err(error.into());
    }
    Ok(())
}

pub(crate) fn schedule(
    db: &Connection,
    name: &str,
    every: u32,
    notify: Notification,
) -> Result<()> {
    ensure!(
        db.execute(
            "UPDATE monitors SET due=CASE WHEN due=0 THEN 0 ELSE due-interval_s+? END,
        interval_s=?, notify=? WHERE name=? AND started IS NULL",
            params![every, every, notify as u8, name]
        )? == 1,
        "unknown monitor or cycle running"
    );
    Ok(())
}

pub fn edit(
    db: &Connection,
    name: &str,
    source: Option<String>,
    every: Option<u32>,
    kinds: Option<Vec<String>>,
    notify: Option<bool>,
) -> Result<()> {
    let tx = rusqlite::Transaction::new_unchecked(db, rusqlite::TransactionBehavior::Immediate)?;
    let (old_source, old_kinds): (String, String) = tx
        .query_row(
            "SELECT source,kinds FROM monitors WHERE name=? AND started IS NULL",
            [name],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .context("unknown monitor or cycle running")?;
    let source = source.unwrap_or(old_source);
    let kinds = kinds.unwrap_or_else(|| {
        if source.starts_with("profile:") {
            old_kinds
                .split(',')
                .filter(|k| !k.is_empty())
                .map(str::to_owned)
                .collect()
        } else {
            Vec::new()
        }
    });
    let plan = prepare(&source, &kinds)?;
    ensure!(
        plan.rejected.is_empty(),
        "{} rejected accounts",
        plan.rejected.len()
    );
    tx.execute("UPDATE monitors SET source=?1, kinds=?2, interval_s=coalesce(?3,interval_s),
        notify=coalesce(?4,notify),due=CASE WHEN due=0 OR ?3 IS NULL THEN due ELSE due-interval_s+?3 END
        WHERE name=?5", params![source,kinds.join(","),every,notify,name])?;
    tx.commit()?;
    Ok(())
}

struct Monitor {
    id: i64,
    name: String,
    source: String,
    kinds: String,
    notify: Notification,
}

struct ResultRow {
    status: &'static str,
    completed: usize,
    failed: usize,
    files: usize,
    reason: String,
}

#[cfg(test)]
mod tests {
    use super::Notification::*;

    #[test]
    fn monitor_names_count_characters_and_keep_custom_paths_safe() {
        assert!(super::valid_name("Mis cuentas españolas 1-2_3"));
        let name = "𐐀".repeat(64);
        assert!(super::valid_name(&name));
        let source = super::custom_source(&name);
        let id = &source["custom:".len()..];
        assert!(super::valid_source(id) && id.len() <= 250);
        let legacy = "a".repeat(65);
        assert!(!super::valid_name(&legacy));
        assert!(super::valid_source(&legacy));
        for invalid in ["", "   ", "../otro", "a/b", "a\nb"] {
            assert!(!super::valid_name(invalid));
            assert!(!super::valid_source(invalid));
        }
    }

    #[test]
    fn changes_suppresses_empty_cycles_and_includes_partial_failures() {
        assert!(!Changes.accepts(0, "ok"));
        assert!(Changes.accepts(1, "ok"));
        assert!(Changes.accepts(0, "partial"));
        assert!(Errors.accepts(0, "failed"));
        assert!(!Errors.accepts(4, "ok"));
        assert!(!Content.accepts(0, "error"));
        assert!(!Off.accepts(1, "failed"));
        assert!(All.accepts(0, "ok"));
    }
}
