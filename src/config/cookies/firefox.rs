//! Native Firefox reader. Browser discovery and profile storage remain shared.
use super::StoredCookie;
use std::path::Path;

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
}
