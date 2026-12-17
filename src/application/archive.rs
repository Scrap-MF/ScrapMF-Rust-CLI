//! Download archive — scrapmf's own dedup record, independent from
//! gallery-dl's format.
//!
//! Canonical store (ours): `~/.config/scrapmf/archive/<site>/<account>.jsonl`,
//! append-only, one JSON object per line:
//!
//! ```json
//! {"k":"instagram 3182345678","t":1756000000}
//! ```
//!
//! `k` is the exact key gallery-dl writes into its own archive table
//! (`<category> <id>`), so the record can always be re-fed to gallery-dl.
//! `t` is a unix timestamp of first download. Extra fields may be added later
//! without breaking readers (unknown fields are ignored on load).
//!
//! Working cache: private per-run temporary SQLite database
//! with gallery-dl's schema (`CREATE TABLE archive (entry TEXT PRIMARY KEY)`,
//! column renamed from `file` to `entry` in newer gallery-dl versions; see
//! `gallery_dl/archive.py` of v1.32.17).
//! Before each scrape we seed it with our known keys; after each scrape we
//! drain rows gallery-dl inserted and append them to the JSONL. The cache is
//! disposable only after its completed keys have been consolidated. Failed
//! merges retain a recovery copy rather than discarding completed downloads.

use std::collections::HashSet;
use std::io::{BufRead, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

/// Canonical JSONL entry. Unknown extra fields in stored lines are ignored.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Entry {
    /// gallery-dl archive key: `"<category> <id>"`.
    pub k: String,
    /// Unix timestamp (seconds) of first download.
    pub t: i64,
}

// ─── Paths ──────────────────────────────────────────────────────────────────

fn sanitize_component(name: &str) -> String {
    crate::util::sanitize_component(name, 64, "misc")
}

/// Canonical archive file: `<config>/archive/<site>/<account>.jsonl`.
pub fn entries_path(site: &str, account: &str) -> Option<PathBuf> {
    crate::config::config_path()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .map(|base| {
            base.join("archive")
                .join(sanitize_component(site))
                .join(format!("{}.jsonl", sanitize_component(account)))
        })
}

/// Disposable sqlite cache: `<data>/cache/archive/<site>/<account>.sqlite`.
pub fn cache_path(site: &str, account: &str) -> Option<PathBuf> {
    dirs::data_dir().map(|p| {
        p.join("scrapmf/cache/archive")
            .join(sanitize_component(site))
            .join(format!("{}.sqlite", sanitize_component(account)))
    })
}

// ─── URL → (site, account) ─────────────────────────────────────────────────

/// Derive `(site, account)` for supported sites; `None` when the URL does not
/// belong to a known site shape (v1: unknown URLs are not archived).
/// Delegates to the central `crate::sites` registry.
pub fn site_account_from_url(url: &str) -> Option<(String, String)> {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))?;
    let rest = rest.strip_prefix("www.").unwrap_or(rest);
    let (host, full_path) = rest.split_once('/')?;
    let path = full_path.split(['?', '#']).next().unwrap_or(full_path);
    crate::sites::registry::site_account_from_host(host, full_path, path)
}

// ─── JSONL canonical store ─────────────────────────────────────────────────

fn parse_line(line: &str) -> Option<Entry> {
    let v: serde_json::Value = serde_json::from_str(line).ok()?;
    let k = v.get("k")?.as_str()?.to_string();
    let t = v.get("t").and_then(serde_json::Value::as_i64).unwrap_or(0);
    Some(Entry { k, t })
}

/// Load all keys recorded for this scope. Missing file → empty set.
pub fn load_keys(path: &Path) -> std::io::Result<HashSet<String>> {
    let f = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(HashSet::new()),
        Err(error) => return Err(error),
    };
    let mut out = HashSet::new();
    let mut reader = std::io::BufReader::new(f);
    let mut bytes = Vec::new();
    let mut line_number = 0;
    while reader.read_until(b'\n', &mut bytes)? != 0 {
        line_number += 1;
        let line = bytes.trim_ascii();
        if line.is_empty() {
            bytes.clear();
            continue;
        }
        if let Some(e) = std::str::from_utf8(line).ok().and_then(parse_line) {
            out.insert(e.k);
        } else {
            // Do not log raw records: archive keys reveal archived accounts.
            tracing::warn!(path = %path.display(), line = line_number, "ignoring malformed archive record");
        }
        bytes.clear();
    }
    Ok(out)
}

/// Append entries (deduplicated against `existing`) as JSONL lines.
/// Creates parent dirs and the file with 0600 (it lists user content).
pub fn append_entries(
    path: &Path,
    existing: &HashSet<String>,
    keys: impl IntoIterator<Item = String>,
) -> std::io::Result<usize> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
        }
    }
    // Lock a separate file so all writers observe the latest canonical keys.
    // Per-run SQLite caches are independent; only this short merge is serialized.
    let lock_path = path.with_extension("jsonl.lock");
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(lock_path)?;
    fs2::FileExt::lock_exclusive(&lock)?;
    let mut known = load_keys(path)?;
    known.extend(existing.iter().cloned());
    // Deduplicate the incoming keys first: the provider can emit the same key
    // more than once in a single run, and the archive must not grow with
    // redundant rows.
    let mut seen = std::collections::HashSet::new();
    let fresh: Vec<String> = keys
        .into_iter()
        .filter(|k| !known.contains(k))
        .filter(|k| seen.insert(k.clone()))
        .collect();
    if fresh.is_empty() {
        return Ok(0);
    }
    let mut options = std::fs::OpenOptions::new();
    options.create(true).read(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut f = options.open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = f.set_permissions(std::fs::Permissions::from_mode(0o600));
    }
    // A crash may leave a partial record or valid JSON without a newline.
    // Preserve those bytes, but never concatenate the next entry onto them.
    let needs_separator = if f.metadata()?.len() > 0 {
        f.seek(SeekFrom::End(-1))?;
        let mut last = [0];
        f.read_exact(&mut last)?;
        last[0] != b'\n'
    } else {
        false
    };
    let mut w = BufWriter::new(&f);
    if needs_separator {
        w.write_all(b"\n")?;
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let mut n = 0;
    for k in &fresh {
        serde_json::to_writer(
            &mut w,
            &Entry {
                k: k.clone(),
                t: now,
            },
        )?;
        w.write_all(b"\n")?;
        n += 1;
    }
    w.flush()?;
    f.sync_all()?;
    Ok(n)
}

// ─── Sqlite working cache (gallery-dl compatible) ──────────────────────────

/// Seed the cache sqlite with `keys` using gallery-dl's exact schema (v1.32.17):
/// `CREATE TABLE IF NOT EXISTS archive (entry TEXT PRIMARY KEY) WITHOUT ROWID`.
/// The column is `entry` — older gallery-dl used `file`, but the pinned version
/// queries `WHERE entry=?` and fails with "no such column: entry" against the
/// old schema. Verified unchanged across 1.32.9..1.32.17: the archive module
/// changed its connection handling, not its DDL. The 1.32.16..1.32.17 diff was
/// checked line by line rather than assumed — it is three cosmetic edits
/// (`isinstance()` -> `__class__ is`, `binascii` -> `util.b64decode`, and the
/// removal of the "replacement fields in string archive paths are no longer
/// supported" error). We pass a plain `PathBuf`, never a string with `{...}`,
/// so that last one cannot apply to us. Creates/overwrites the DB at
/// `path` and its parent dirs.
pub fn seed_cache(path: &Path, keys: &HashSet<String>) -> anyhow::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
        crate::config::restrict_perms(dir, true);
    }
    // Start fresh: the JSONL is the source of truth, the cache is disposable.
    let _ = std::fs::remove_file(path);
    let conn = rusqlite::Connection::open(path)?;
    conn.execute_batch("PRAGMA journal_mode=OFF")?;
    conn.execute(
        "CREATE TABLE IF NOT EXISTS \"archive\" (entry TEXT PRIMARY KEY) WITHOUT ROWID",
        [],
    )?;
    conn.execute_batch("BEGIN")?;
    {
        let mut stmt = conn.prepare("INSERT OR IGNORE INTO \"archive\" (entry) VALUES (?1)")?;
        for k in keys {
            stmt.execute([k])?;
        }
    }
    conn.execute_batch("COMMIT")?;
    Ok(())
}

/// Read every key currently in the cache's archive table.
pub fn drain_cache(path: &Path) -> anyhow::Result<HashSet<String>> {
    let conn =
        rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let mut out = HashSet::new();
    let mut stmt = conn.prepare("SELECT entry FROM \"archive\"")?;
    let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
    for r in rows {
        out.insert(r?);
    }
    Ok(out)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn load_keys_reports_non_missing_open_errors() {
        let dir = tempfile::tempdir().unwrap();
        let parent = dir.path().join("not-a-directory");
        std::fs::write(&parent, "blocked").unwrap();
        assert!(load_keys(&parent.join("archive.jsonl")).is_err());
    }

    #[test]
    fn load_keys_reports_directory_instead_of_empty_history() {
        let dir = tempfile::tempdir().unwrap();
        assert!(load_keys(dir.path()).is_err());
    }

    #[test]
    fn append_after_partial_json_preserves_completed_keys() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("archive.jsonl");
        let original = "{\"k\":\"instagram first\",\"t\":1}\n{\"k\":\"interrupted";
        std::fs::write(&path, original).unwrap();
        append_entries(&path, &HashSet::new(), ["instagram second".into()]).unwrap();
        assert_eq!(
            load_keys(&path).unwrap(),
            HashSet::from(["instagram first".into(), "instagram second".into()])
        );
        assert!(std::fs::read_to_string(path).unwrap().starts_with(original));
    }

    #[test]
    fn append_after_complete_json_without_newline_keeps_both_keys() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("archive.jsonl");
        std::fs::write(&path, "{\"k\":\"instagram first\",\"t\":1}").unwrap();
        append_entries(&path, &HashSet::new(), ["instagram second".into()]).unwrap();
        assert_eq!(load_keys(&path).unwrap().len(), 2);
    }

    #[test]
    fn interrupted_utf8_tail_does_not_hide_completed_records() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("archive.jsonl");
        std::fs::write(
            &path,
            b"{\"k\":\"instagram first\",\"t\":1}\n{\"k\":\"\xe2\x82",
        )
        .unwrap();
        append_entries(&path, &HashSet::new(), ["instagram second".into()]).unwrap();
        assert_eq!(load_keys(&path).unwrap().len(), 2);
    }

    #[test]
    fn concurrent_merges_do_not_duplicate_or_lose_entries() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("account.jsonl");
        std::thread::scope(|scope| {
            for _ in 0..4 {
                let path = &path;
                scope.spawn(move || {
                    append_entries(
                        path,
                        &HashSet::new(),
                        ["instagram 1".into(), "instagram 2".into()],
                    )
                    .unwrap();
                });
            }
        });
        assert_eq!(std::fs::read_to_string(&path).unwrap().lines().count(), 2);
        assert_eq!(load_keys(&path).unwrap().len(), 2);
    }

    fn tmpfile(name: &str) -> PathBuf {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join(name);
        std::mem::forget(d); // keep alive for the test duration
        p
    }

    #[test]
    fn sanitize_components() {
        assert_eq!(sanitize_component("instagram"), "instagram");
        assert_eq!(sanitize_component("../etc/passwd"), "___etc_passwd");
        assert_eq!(sanitize_component(""), "misc");
        assert_eq!(sanitize_component(&"a".repeat(100)).len(), 64);
    }

    #[test]
    fn site_account_parsing() {
        assert_eq!(
            site_account_from_url("https://www.instagram.com/foo.bar/?hl=es"),
            Some(("instagram".into(), "foo.bar".into()))
        );
        assert_eq!(
            site_account_from_url("https://www.instagram.com/stories/name/123"),
            Some(("instagram".into(), "name".into()))
        );
        assert_eq!(
            site_account_from_url("https://www.instagram.com/p/CODE/"),
            None
        );
        assert_eq!(
            site_account_from_url("https://www.tiktok.com/@some.user/video/123"),
            Some(("tiktok".into(), "some.user".into()))
        );
        assert_eq!(
            site_account_from_url("https://x.com/person/media"),
            Some(("twitter".into(), "person".into()))
        );
        assert_eq!(
            site_account_from_url("https://vsco.co/artist/gallery"),
            Some(("vsco".into(), "artist".into()))
        );
        // structural paths are not accounts
        assert_eq!(site_account_from_url("https://x.com/i/status/1"), None);
        assert_eq!(site_account_from_url("https://example.com/a"), None);
    }

    #[test]
    fn jsonl_roundtrip_and_dedup() {
        let path = tmpfile("acc.jsonl");
        let mut known = load_keys(&path).unwrap();
        assert!(known.is_empty());

        let n = append_entries(
            &path,
            &known,
            vec!["instagram 1".into(), "instagram 2".into()],
        )
        .unwrap();
        assert_eq!(n, 2);
        known.extend(["instagram 1".into(), "instagram 2".into()]);

        // duplicate appends are skipped
        let n = append_entries(
            &path,
            &known,
            vec!["instagram 2".into(), "instagram 3".into()],
        )
        .unwrap();
        assert_eq!(n, 1);

        let keys = load_keys(&path).unwrap();
        assert_eq!(keys.len(), 3);
        assert!(keys.contains("instagram 3"));
    }

    #[test]
    fn jsonl_tolerates_malformed_lines() {
        let path = tmpfile("bad.jsonl");
        std::fs::write(
            &path,
            "{\"k\":\"a 1\",\"t\":5}\nnot json\n{\"k\":\"b 2\"}\n\n",
        )
        .unwrap();
        let keys = load_keys(&path).unwrap();
        assert_eq!(keys.len(), 2);
    }

    #[test]
    fn sqlite_seed_drain_roundtrip() {
        let path = tmpfile("cache.sqlite");
        let mut keys = HashSet::new();
        keys.insert("tiktok 111".to_string());
        keys.insert("tiktok 222".to_string());
        seed_cache(&path, &keys).unwrap();

        // gallery-dl adds one more during the "run" (pinned schema: entry column)
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute("INSERT INTO \"archive\" (entry) VALUES ('tiktok 333')", [])
            .unwrap();
        drop(conn);

        let all = drain_cache(&path).unwrap();
        assert_eq!(all.len(), 3);
        let new: Vec<String> = all.difference(&keys).cloned().collect();
        assert_eq!(new, vec!["tiktok 333".to_string()]);
    }

    #[test]
    fn drain_missing_cache_is_error_free_empty_via_seed_first() {
        // seeding creates the db even with zero keys
        let path = tmpfile("empty.sqlite");
        seed_cache(&path, &HashSet::new()).unwrap();
        let all = drain_cache(&path).unwrap();
        assert!(all.is_empty());
    }
}
