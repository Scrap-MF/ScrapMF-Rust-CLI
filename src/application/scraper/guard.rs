//! Shared, fail-closed safety state for all scraping entry points.
//! Locks serialize a selected (site, session source) across CLI processes;
//! SQLite keeps explicit restrictions across restarts. No cookie values or
//! paths are written to the database: its key is a SHA-256 of the source.
use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::Duration;
mod queue;

use anyhow::{Context, Result};
use rusqlite::{Connection, OptionalExtension, params};
use sha2::{Digest, Sha256};

use super::diagnostics::FailureKind;
use super::models::ScrapeRequest;

#[derive(Debug)]
pub struct Restriction {
    pub id: String,
    pub site: String,
    pub reason: String,
    pub since: i64,
    pub retry_at: Option<i64>,
}

fn root() -> Result<PathBuf> {
    let config = crate::config::config_path().context("cannot locate session safety state")?;
    Ok(config
        .parent()
        .context("config path has no parent")?
        .join("session-safety"))
}

fn prepare_dir(path: &Path) -> Result<()> {
    std::fs::create_dir_all(path).with_context(|| format!("create {}", path.display()))?;
    crate::config::restrict_perms(path, true);
    Ok(())
}

fn private_file(path: &Path) -> Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options
        .open(path)
        .with_context(|| format!("open {}", path.display()))?;
    crate::config::restrict_perms(path, false);
    Ok(file)
}

fn open_db(root: &Path) -> Result<Connection> {
    prepare_dir(root)?;
    let path = root.join("restrictions.sqlite");
    let _file = private_file(&path)?;
    let db = Connection::open(&path).context("open safety database")?;
    db.busy_timeout(Duration::from_secs(2))?;
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS restrictions (
            id TEXT PRIMARY KEY,
            site TEXT NOT NULL,
            reason TEXT NOT NULL,
            since INTEGER NOT NULL
        );
        CREATE TABLE IF NOT EXISTS retry_deadlines (
            id TEXT PRIMARY KEY, retry_at INTEGER NOT NULL
        );
        CREATE TABLE IF NOT EXISTS restriction_aliases (
            alias TEXT PRIMARY KEY, owner TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS waiters (
            ticket INTEGER PRIMARY KEY AUTOINCREMENT, id TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS waiter_order ON waiters(id, ticket);
        CREATE TABLE IF NOT EXISTS activity (
            id TEXT PRIMARY KEY, last_ms INTEGER NOT NULL, running INTEGER NOT NULL
        );",
    )?;
    Ok(db)
}

fn retry_at(message: &str, now: i64) -> Option<i64> {
    message
        .lines()
        .filter_map(|line| {
            let offset = line.to_ascii_lowercase().find("retry-after:")?;
            let raw = line[offset + "retry-after:".len()..].trim();
            let digits = raw.split_whitespace().next()?;
            if digits.bytes().all(|b| b.is_ascii_digit()) {
                // `now` is truncated to seconds; round up, never release early.
                return Some(
                    now.saturating_add(digits.parse().unwrap_or(i64::MAX))
                        .saturating_add(1),
                );
            }
            let date = httpdate::parse_http_date(raw).ok()?;
            Some(date.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs() as i64)
        })
        .max()
}

fn source(req: &ScrapeRequest) -> String {
    match (&req.cookies_file, &req.cookies_from_browser) {
        (Some(path), _) => {
            let path = path.canonicalize().unwrap_or_else(|_| path.clone());
            format!("file:{}", path.display())
        }
        (None, Some(browser)) => format!("browser:{browser}"),
        (None, None) => "anonymous".to_string(),
    }
}

fn site(url: &str) -> Result<String> {
    let parsed = url::Url::parse(url).context("invalid URL for safety scope")?;
    crate::sites::registry::find_by_url(url)
        .map(|spec| spec.id.to_string())
        .or_else(|| parsed.host_str().map(str::to_owned))
        .context("URL has no host for safety scope")
}

fn key(site: &str, source: &str) -> String {
    let mut hash = Sha256::new();
    hash.update(site.as_bytes());
    hash.update([0]);
    hash.update(source.as_bytes());
    hex::encode(hash.finalize())
}

// Keep the legacy source lock as well: replacing a file must not clear
// its pause. Copies of the same session also share a token-derived lock.
fn scopes(site: &str, source: &str, contents: &str) -> Vec<String> {
    use crate::config::cookies::{domains_for_site, parse_netscape, parse_source_metadata};
    let mut keys = vec![key(site, source)];
    if let Some(meta) = parse_source_metadata(contents)
        && meta.networks.iter().any(|network| network == site)
    {
        keys.push(key(site, &format!("browser:{}", meta.browser)));
    }
    for cookie in parse_netscape(contents).unwrap_or_default() {
        let domain = cookie.domain.trim_start_matches('.').to_ascii_lowercase();
        if !domains_for_site(site)
            .iter()
            .any(|d| domain == *d || domain.ends_with(&format!(".{d}")))
        {
            continue;
        }
        if matches!(
            cookie.name.as_str(),
            "sessionid" | "sessionid_ss" | "auth_token" | "xs" | "sessionid_secure"
        ) && !cookie.value.is_empty()
        {
            keys.push(key(site, &format!("token:{}", cookie.value)));
        }
        // Stable account cookies can link separate logins without contacting
        // the site. Never infer identity from a display name or device cookie.
        let value = cookie.value.trim_matches('"');
        let account = match (site, cookie.name.as_str()) {
            ("instagram" | "threads", "ds_user_id") | ("facebook", "c_user") => Some(value),
            ("twitter", "twid") => value
                .strip_prefix("u=")
                .or_else(|| value.strip_prefix("u%3D")),
            ("instagram", "sessionid") => value
                .split_once(':')
                .or_else(|| value.split_once("%3A"))
                .map(|(id, _)| id),
            ("tiktok", "uid_tt" | "uid_tt_ss")
                if value.len() >= 16 && value.bytes().all(|b| b.is_ascii_hexdigit()) =>
            {
                keys.push(key(site, &format!("account:{value}")));
                None
            }
            _ => None,
        };
        if let Some(id) = account
            && id.parse::<u64>().is_ok_and(|id| id > 0)
        {
            keys.push(key(site, &format!("account:{id}")));
        }
    }
    keys.sort();
    keys.dedup();
    keys
}

/// A lock remains held until the scrape and archive finalization finish.
pub struct SessionGuard {
    pub id: String,
    pub site: String,
    root: PathBuf,
    _lock: File,
    active: bool,
}

fn now_ms() -> Result<i64> {
    Ok(std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_millis()
        .try_into()?)
}

impl Drop for SessionGuard {
    fn drop(&mut self) {
        // Record completion before unlocking. A failed write leaves running=1,
        // which forces a full quiet interval on the next acquisition.
        if self.active
            && let Err(e) = self.record(false)
        {
            tracing::warn!(error = %e, "could not record session completion");
        }
        // A concurrent fork can briefly retain a copy until exec. Release
        // explicitly so a subsequent manual run never sees that stale lock.
        let _ = fs2::FileExt::unlock(&self._lock);
    }
}

impl SessionGuard {
    #[cfg(test)]
    fn acquire_at(root: &Path, site: String, source: &str) -> Result<Self> {
        let id = key(&site, source);
        Self::lock(root, site, &id, false, &AtomicBool::new(false))
    }

    fn lock(root: &Path, site: String, id: &str, queued: bool, abort: &AtomicBool) -> Result<Self> {
        prepare_dir(root)?;
        let id = id.to_owned();
        let lock_dir = root.join("locks");
        prepare_dir(&lock_dir)?;
        let lock = private_file(&lock_dir.join(format!("{id}.lock")))?;
        let db = open_db(root)?;
        queue::acquire(&db, &lock_dir, &id, &site, &lock, queued, abort)?;
        let blocked: Option<(String, String, i64)> = db
            .query_row(
                "SELECT id, reason, since FROM restrictions WHERE id = ?1 OR id =
                 (SELECT owner FROM restriction_aliases WHERE alias=?1) LIMIT 1",
                [&id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        if let Some((id, reason, since)) = blocked {
            anyhow::bail!(
                "{site} session paused since {since} ({reason}); review the account, then run `scrapmf safety resume {id}`"
            );
        }
        Ok(Self {
            id,
            site,
            root: root.to_path_buf(),
            _lock: lock,
            active: false,
        })
    }

    fn record(&self, running: bool) -> Result<()> {
        open_db(&self.root)?.execute(
            "INSERT OR REPLACE INTO activity(id,last_ms,running) VALUES (?1,?2,?3)",
            params![self.id, now_ms()?, running],
        )?;
        Ok(())
    }

    fn remaining(&self, interval: Duration) -> Result<Duration> {
        let db = open_db(&self.root)?;
        let last: Option<(i64, bool)> = db
            .query_row(
                "SELECT last_ms,running FROM activity WHERE id=?1",
                [&self.id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((last, running)) = last else {
            return Ok(Duration::ZERO);
        };
        if running {
            // We hold the exclusive lock, so the previous owner disappeared.
            return Ok(interval);
        }
        let elapsed = now_ms()?.saturating_sub(last).max(0) as u64;
        Ok(interval.saturating_sub(Duration::from_millis(elapsed)))
    }

    #[cfg(test)]
    fn block(&self, kind: FailureKind) -> Result<()> {
        self.pause(kind, "", std::iter::empty())
    }

    fn pause<'a>(
        &self,
        kind: FailureKind,
        message: &str,
        aliases: impl Iterator<Item = &'a str>,
    ) -> Result<()> {
        let mut connection = open_db(&self.root)?;
        let db = connection.transaction()?;
        let since = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_secs() as i64;
        db.execute(
            "INSERT INTO restrictions (id, site, reason, since) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(id) DO UPDATE SET reason = excluded.reason, since = excluded.since",
            params![self.id, self.site, format!("{kind:?}"), since],
        )?;
        if let Some(deadline) = retry_at(message, since) {
            db.execute(
                "INSERT OR REPLACE INTO retry_deadlines VALUES (?,?)",
                params![self.id, deadline],
            )?;
        }
        for alias in aliases {
            db.execute(
                "INSERT INTO restriction_aliases(alias,owner) VALUES (?1,?2)",
                params![alias, self.id],
            )?;
        }
        db.commit()?;
        Ok(())
    }
}

/// Lock all sites in a request in stable order; cross-site extra URLs cannot
/// evade protection or deadlock another process with the reverse order.
pub struct SessionGuards {
    guards: Vec<SessionGuard>,
}

impl SessionGuards {
    pub(crate) fn acquire(req: &ScrapeRequest, snapshot: Option<&Path>) -> Result<Self> {
        let abort = std::sync::Arc::new(AtomicBool::new(false));
        let _signals = crate::process::cancellation::CancellationSignals::register(abort.clone())?;
        Self::coordinate(
            req,
            false,
            &abort,
            crate::config::load()?.general.session_interval_seconds,
            snapshot,
        )
    }

    pub(super) fn coordinate(
        req: &ScrapeRequest,
        queued: bool,
        abort: &AtomicBool,
        seconds: u32,
        snapshot: Option<&Path>,
    ) -> Result<Self> {
        let root = root()?;
        let source = source(req);
        let mut sites: Vec<String> = std::iter::once(req.url.as_str())
            .chain(req.extra_urls.iter().map(String::as_str))
            .map(site)
            .collect::<Result<_>>()?;
        sites.sort();
        sites.dedup();
        let file = req.cookies_file.as_deref().or(snapshot);
        let contents = file
            .map(std::fs::read_to_string)
            .transpose()?
            .unwrap_or_default();
        let mut guards = Vec::new();
        for site in sites {
            for id in scopes(&site, &source, &contents) {
                guards.push(SessionGuard::lock(&root, site.clone(), &id, queued, abort)?);
            }
        }
        let mut delay = Duration::ZERO;
        for guard in &guards {
            delay = delay.max(guard.remaining(Duration::from_secs(seconds.into()))?);
        }
        let start = std::time::Instant::now();
        while let Some(remaining) = delay.checked_sub(start.elapsed()) {
            queue::wait(abort, remaining)?;
        }
        queue::wait(abort, Duration::ZERO)?;
        if let Some(path) = file {
            anyhow::ensure!(
                std::fs::read_to_string(path)? == contents,
                "session changed while waiting"
            );
        }
        for guard in &mut guards {
            guard.record(true)?;
            guard.active = true;
        }
        Ok(Self { guards })
    }

    pub fn block(&self, url: &str, kind: FailureKind, message: &str) -> Result<()> {
        let site = site(url)?;
        let mut matching = self.guards.iter().filter(|guard| guard.site == site);
        let first = matching
            .next()
            .context("no safety guard for restricted URL")?;
        first.pause(kind, message, matching.map(|guard| guard.id.as_str()))
    }
}

pub fn list() -> Result<Vec<Restriction>> {
    let root = root()?;
    if !root.join("restrictions.sqlite").exists() {
        return Ok(Vec::new());
    }
    let db = open_db(&root)?;
    let mut stmt =
        db.prepare("SELECT id, site, reason, since, retry_at FROM restrictions LEFT JOIN retry_deadlines USING(id) ORDER BY since, id")?;
    let rows = stmt.query_map([], |row| {
        Ok(Restriction {
            id: row.get(0)?,
            site: row.get(1)?,
            reason: row.get(2)?,
            since: row.get(3)?,
            retry_at: row.get(4)?,
        })
    })?;
    rows.collect::<rusqlite::Result<Vec<_>>>()
        .map_err(Into::into)
}

/// Only a deliberate user action can clear a pause. Refuse to do so while
/// another process is currently using that session.
pub fn resume(id: &str) -> Result<bool> {
    anyhow::ensure!(
        id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit()),
        "invalid session ID"
    );
    let root = root()?;
    if !root.join("restrictions.sqlite").exists() {
        return Ok(false);
    }
    let lock = private_file(&root.join("locks").join(format!("{id}.lock")))?;
    fs2::FileExt::try_lock_exclusive(&lock)
        .context("session currently in use; cannot resume it yet")?;
    let mut db = open_db(&root)?;
    let tx = db.transaction()?;
    let remaining: Option<i64> = tx
        .query_row(
            "SELECT retry_at-unixepoch() FROM retry_deadlines WHERE id=? AND retry_at>unixepoch()",
            [id],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(seconds) = remaining {
        anyhow::bail!("Retry-After: wait at least {seconds}s before resuming this session");
    }
    tx.execute("DELETE FROM retry_deadlines WHERE id=?1", [id])?;
    tx.execute("DELETE FROM restriction_aliases WHERE owner=?1", [id])?;
    let removed = tx.execute("DELETE FROM restrictions WHERE id = ?1", [id])?;
    tx.commit()?;
    Ok(removed != 0)
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn retry_after_parses_http_dates_and_uses_longest_deadline() {
        assert_eq!(
            retry_at(
                "HTTP Error 429; Retry-After: Sun, 06 Nov 1994 08:49:37 GMT",
                0
            ),
            Some(784111777)
        );
        assert_eq!(retry_at("retry-after: 15\nRetry-After: 2", 100), Some(116));
        assert_eq!(retry_at("Retry-After: -1", 100), None);
    }

    #[test]
    fn different_exports_link_accounts_only_on_matching_domains() {
        let a = scopes(
            "instagram",
            "file:a",
            ".instagram.com\tTRUE\t/\tTRUE\t0\tsessionid\t12345%3Afirst",
        );
        for (domain, value, shared) in [
            ("instagram.com", "12345", true),
            ("instagram.com", "12346", false),
            ("fakeinstagram.com", "12345", false),
        ] {
            let b = scopes(
                "instagram",
                "file:b",
                &format!(".{domain}\tTRUE\t/\tTRUE\t0\tds_user_id\t{value}"),
            );
            assert_eq!(b.iter().any(|id| a.contains(id)), shared);
        }
    }

    #[test]
    fn shared_guard_stops_concurrent_and_later_runs_until_manual_resume() {
        let root = tempfile::tempdir().expect("tempdir");
        let first = SessionGuard::acquire_at(root.path(), "instagram".into(), "browser:firefox")
            .expect("first lock");
        assert!(
            SessionGuard::acquire_at(root.path(), "instagram".into(), "browser:firefox").is_err()
        );
        assert!(SessionGuard::acquire_at(root.path(), "tiktok".into(), "browser:firefox").is_ok());
        first.block(FailureKind::RateLimited).expect("persist");
        let id = first.id.clone();
        drop(first);
        assert!(
            SessionGuard::acquire_at(root.path(), "instagram".into(), "browser:firefox").is_err()
        );
        let db = open_db(root.path()).expect("db");
        assert_eq!(
            db.execute("DELETE FROM restrictions WHERE id = ?1", [id])
                .expect("resume"),
            1
        );
        assert!(
            SessionGuard::acquire_at(root.path(), "instagram".into(), "browser:firefox").is_ok()
        );
    }

    #[test]
    fn keys_never_contain_cookie_paths_or_tokens() {
        let id = key("instagram", "file:/private/cookies/session.txt");
        assert_eq!(id.len(), 64);
        assert!(!id.contains("cookies"));
        assert_ne!(id, key("tiktok", "file:/private/cookies/session.txt"));
    }

    #[test]
    fn activity_survives_reopen_and_crashed_owner_costs_a_full_interval() {
        let dir = tempfile::tempdir().expect("tempdir");
        let lock =
            || SessionGuard::acquire_at(dir.path(), "threads".into(), "anonymous").expect("lock");
        let mut first = lock();
        let gap = Duration::from_secs(60);
        assert_eq!(first.remaining(gap).expect("new"), Duration::ZERO);
        first.record(true).expect("start");
        drop(first); // no completion record: simulate process loss
        first = lock();
        assert_eq!(first.remaining(gap).expect("crash"), gap);
        first.active = true;
        drop(first);
        let next = lock();
        assert!(next.remaining(gap).expect("recent") > Duration::ZERO);
        assert_eq!(
            next.remaining(Duration::ZERO).expect("disabled"),
            Duration::ZERO
        );
    }

    #[test]
    fn queued_session_waits_for_another_process_then_acquires() {
        const CHILD_ROOT: &str = "SCRAPMF_TEST_QUEUED_SESSION_ROOT";
        let id = key("threads", "anonymous");
        if let Some(root) = std::env::var_os(CHILD_ROOT) {
            let _guard = SessionGuard::lock(
                Path::new(&root),
                "threads".into(),
                &id,
                true,
                &AtomicBool::new(false),
            )
            .expect("acquire after parent releases");
            return;
        }

        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        let owner = SessionGuard::acquire_at(root, "threads".into(), "anonymous").expect("owner");
        let db = open_db(root).expect("database");
        let mut child =
            std::process::Command::new(std::env::current_exe().expect("test executable"))
                .arg("queued_session_waits_for_another_process_then_acquires")
                .env(CHILD_ROOT, root)
                .spawn()
                .expect("waiter process");
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let queued = loop {
            let waiting: bool = db
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM waiters WHERE id=?)",
                    [&id],
                    |r| r.get(0),
                )
                .expect("ticket");
            if waiting
                || child.try_wait().expect("child status").is_some()
                || std::time::Instant::now() >= deadline
            {
                break waiting;
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        drop(owner);
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while child.try_wait().expect("child status").is_none()
            && std::time::Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(10));
        }
        if child.try_wait().expect("child status").is_none() {
            child.kill().expect("stop stuck waiter");
        }
        assert!(child.wait().expect("reap waiter").success());
        assert!(queued, "waiter never published a ticket");
    }

    #[test]
    fn queue_recovers_dead_tickets_and_rechecks_pause_after_owner_finishes() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        let first = SessionGuard::acquire_at(root, "threads".into(), "anonymous").expect("owner");
        let db = open_db(root).expect("db");
        db.execute("INSERT INTO waiters(id) VALUES (?)", [&first.id])
            .expect("stale");
        let cancelled = AtomicBool::new(true);
        let result = SessionGuard::lock(root, "threads".into(), &first.id, true, &cancelled);
        assert!(result.is_err_and(|e| crate::error::is_aborted(&e)));
        let count = || {
            db.query_row("SELECT count(*) FROM waiters", [], |r| r.get::<_, i64>(0))
                .expect("count")
        };
        assert_eq!(count(), 0);
        std::thread::scope(|scope| {
            let waiter = scope.spawn(|| {
                SessionGuard::lock(
                    root,
                    "threads".into(),
                    &key("threads", "anonymous"),
                    true,
                    &AtomicBool::new(false),
                )
            });
            let deadline = std::time::Instant::now() + Duration::from_secs(3);
            while count() == 0 && std::time::Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(10));
            }
            let waiting = count();
            first.block(FailureKind::RateLimited).expect("block");
            drop(first);
            assert_eq!(waiting, 1);
            assert!(
                waiter
                    .join()
                    .expect("join")
                    .is_err_and(|e| e.to_string().contains("session paused"))
            );
        });
        assert_eq!(count(), 0);
    }
}
