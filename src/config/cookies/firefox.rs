//! Native Firefox reader. Browser discovery and profile storage remain shared.
use super::StoredCookie;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Make a consistent SQLite snapshot. The online backup API includes committed
/// WAL pages and avoids racing separate copies of the database and WAL files.
pub(super) fn snapshot_database(
    source: &Path,
    destination: &Path,
    abort: &AtomicBool,
    timeout: Duration,
) -> Result<(), String> {
    let start = Instant::now();
    let source = rusqlite::Connection::open_with_flags(
        source,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|error| format!("cannot open Firefox cookie database: {error}"))?;
    source
        .busy_timeout(Duration::ZERO)
        .map_err(|error| format!("cannot configure Firefox cookie database: {error}"))?;
    let mut destination = rusqlite::Connection::open(destination)
        .map_err(|error| format!("cannot create Firefox cookie snapshot: {error}"))?;
    let backup_error = |error| format!("cannot snapshot Firefox cookie database: {error}");
    let backup = rusqlite::backup::Backup::new(&source, &mut destination).map_err(backup_error)?;
    loop {
        if abort.load(Ordering::Relaxed) {
            return Err("Firefox cookie snapshot cancelled".into());
        }
        let remaining = timeout.saturating_sub(start.elapsed());
        if remaining.is_zero() {
            return Err("timed out taking Firefox cookie snapshot".into());
        }
        use rusqlite::backup::StepResult;
        match backup.step(64).map_err(backup_error)? {
            StepResult::Done => return Ok(()),
            StepResult::More => continue,
            StepResult::Busy | StepResult::Locked => {
                std::thread::sleep(remaining.min(Duration::from_millis(25)));
            }
            _ => return Err("unexpected Firefox cookie snapshot state".into()),
        }
    }
}

pub(super) fn read_cookies(database: &Path, domains: &[&str]) -> Result<Vec<StoredCookie>, String> {
    let connection =
        rusqlite::Connection::open_with_flags(database, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|error| format!("cannot open Firefox cookie snapshot: {error}"))?;
    connection
        .busy_timeout(std::time::Duration::from_secs(2))
        .map_err(|error| format!("cannot configure Firefox snapshot: {error}"))?;
    let mut statement = connection.prepare(
        "SELECT host, name, value, path, COALESCE(expiry, 0), isSecure, isHttpOnly FROM moz_cookies"
    ).map_err(|error| format!("unsupported Firefox cookie schema: {error}"))?;
    let rows = statement
        .query_map([], |row| {
            Ok(StoredCookie {
                domain: row.get(0)?,
                name: row.get(1)?,
                value: row.get(2)?,
                path: row.get(3)?,
                expires: row.get(4)?,
                secure: row.get::<_, i64>(5)? != 0,
                http_only: row.get::<_, i64>(6)? != 0,
                include_subdomains: true,
                encrypted_value: Vec::new(),
            })
        })
        .map_err(|error| format!("cannot query Firefox snapshot: {error}"))?;
    let mut cookies = Vec::new();
    for row in rows {
        let cookie = row.map_err(|_| "cannot decode a Firefox cookie row".to_string())?;
        if !cookie.name.is_empty()
            && domains.iter().any(|domain| {
                cookie.domain == *domain || cookie.domain.ends_with(&format!(".{domain}"))
            })
        {
            cookies.push(cookie);
        }
    }
    Ok(cookies)
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn native_reader_filters_domains_without_tsv_or_external_tools() {
        let root = tempfile::tempdir().expect("tempdir");
        let database = root.path().join("cookies.sqlite");
        let connection = rusqlite::Connection::open(&database).expect("database");
        connection
            .execute_batch(
                "CREATE TABLE moz_cookies (
                host TEXT, name TEXT, value TEXT, path TEXT, expiry INTEGER,
                isSecure INTEGER, isHttpOnly INTEGER
            );
            INSERT INTO moz_cookies VALUES
                ('.instagram.com', 'sessionid', 'synthetic', '/', NULL, 1, 1),
                ('evilinstagram.com', 'sessionid', 'unrelated', '/', 0, 0, 0);",
            )
            .expect("fixture");
        drop(connection);
        let cookies = read_cookies(&database, &["instagram.com"]).expect("read");
        assert_eq!(cookies.len(), 1);
        assert_eq!(cookies[0].expires, 0);
        assert!(cookies[0].secure && cookies[0].http_only);
    }

    #[test]
    fn exclusive_writer_cannot_hold_a_snapshot_past_timeout_or_cancellation() {
        let root = tempfile::tempdir().expect("tempdir");
        let database = root.path().join("locked.sqlite");
        let snapshot = root.path().join("snapshot.sqlite");
        let writer = rusqlite::Connection::open(&database).expect("database");
        writer
            .execute_batch("CREATE TABLE fixture(n); BEGIN EXCLUSIVE;")
            .expect("lock");

        let abort = AtomicBool::new(false);
        let result = snapshot_database(&database, &snapshot, &abort, Duration::from_millis(100));
        assert!(result.is_err_and(|error| error.contains("timed out")));

        std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(Duration::from_millis(50));
                abort.store(true, Ordering::Relaxed);
            });
            let result = snapshot_database(&database, &snapshot, &abort, Duration::from_secs(3));
            assert!(result.is_err_and(|error| error.contains("cancelled")));
        });
    }

    #[test]
    fn snapshot_includes_committed_wal_pages() {
        let root = tempfile::tempdir().expect("tempdir");
        let database = root.path().join("cookies.sqlite");
        let snapshot = root.path().join("snapshot.sqlite");
        let connection = rusqlite::Connection::open(&database).expect("database");
        connection
            .execute_batch(
                "PRAGMA journal_mode=WAL;
                 CREATE TABLE moz_cookies (
                    host TEXT, name TEXT, value TEXT, path TEXT, expiry INTEGER,
                    isSecure INTEGER, isHttpOnly INTEGER
                 );",
            )
            .expect("schema");
        connection
            .execute(
                "INSERT INTO moz_cookies VALUES (?1, ?2, ?3, '/', 0, 0, 0)",
                (".instagram.com", "sessionid", "from-wal"),
            )
            .expect("WAL insert");
        snapshot_database(
            &database,
            &snapshot,
            &AtomicBool::new(false),
            Duration::from_secs(2),
        )
        .expect("snapshot");
        let cookies = read_cookies(&snapshot, &["instagram.com"]).expect("read snapshot");
        assert_eq!(cookies.len(), 1);
        assert_eq!(cookies[0].value, "from-wal");
        drop(connection);
    }
}
