use std::path::{Path, PathBuf};

use super::{StoredCookie, domains_for_site, save_profile, to_netscape_with_source};

fn newest_firefox_cookie_db() -> Option<PathBuf> {
    let root = if cfg!(windows) {
        dirs::config_dir()?
            .join("Mozilla")
            .join("Firefox")
            .join("Profiles")
    } else {
        dirs::home_dir()?.join(".mozilla").join("firefox")
    };
    let mut best: Option<(std::time::SystemTime, PathBuf)> = None;
    for entry in std::fs::read_dir(&root).ok()?.flatten() {
        let db = entry.path().join("cookies.sqlite");
        if !db.is_file() {
            continue;
        }
        if let Ok(meta) = std::fs::metadata(&db) {
            let mtime = meta.modified().ok();
            match (mtime, &best) {
                (Some(t), Some((bt, _))) if t <= *bt => {}
                (Some(t), _) => best = Some((t, db)),
                _ => {}
            }
        }
    }
    best.map(|(_, p)| p)
}

/// Read Firefox cookies from a copied `cookies.sqlite` using the embedded
/// `rusqlite` (bundled SQLite) — no external `sqlite3`/`python` required.
///
/// Returns the filtered cookies for `domains`, or an error if the database
/// cannot be read or its schema is unexpected (caller falls back to the
/// external reader).
/// Read Firefox cookies from a copied `cookies.sqlite` using the embedded
/// `rusqlite` (bundled SQLite) — no external `sqlite3`/`python` required.
///
/// Returns the filtered cookies for `domains`, or an error if the database
/// cannot be read or its schema is unexpected (caller falls back to the
/// external reader).
pub(crate) fn read_firefox_cookies_rusqlite(
    db_copy: &std::path::Path,
    domains: &[&str],
) -> Result<Vec<StoredCookie>, String> {
    let conn = rusqlite::Connection::open_with_flags(
        db_copy,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .map_err(|e| format!("rusqlite open failed: {e}"))?;

    // Probe the schema: older Firefox versions may lack isHttpOnly or use
    // different column names. If the query fails, the caller falls back.
    let mut stmt = conn
        .prepare("SELECT host, name, value, path, COALESCE(expiry, 0), isSecure, isHttpOnly FROM moz_cookies")
        .map_err(|e| format!("rusqlite prepare failed: {e}"))?;

    let mut rows = stmt
        .query([])
        .map_err(|e| format!("rusqlite query failed: {e}"))?;

    let mut out: Vec<StoredCookie> = Vec::new();
    while let Some(row) = rows.next().map_err(|e| format!("rusqlite row failed: {e}"))? {
        let host: String = row.get(0).map_err(|e| format!("rusqlite col0: {e}"))?;
        let name: String = row.get(1).map_err(|e| format!("rusqlite col1: {e}"))?;
        if name.is_empty() {
            continue;
        }
        let value: String = row.get(2).map_err(|e| format!("rusqlite col2: {e}"))?;
        let path: String = row.get(3).map_err(|e| format!("rusqlite col3: {e}"))?;
        let expires: i64 = row.get(4).map_err(|e| format!("rusqlite col4: {e}"))?;
        let secure_int: i64 = row.get(5).map_err(|e| format!("rusqlite col5: {e}"))?;
        let http_only_int: i64 = row.get(6).map_err(|e| format!("rusqlite col6: {e}"))?;

        let cookie = StoredCookie {
            encrypted_value: Vec::new(),
            domain: host.clone(),
            include_subdomains: true,
            path,
            secure: secure_int == 1,
            expires,
            name,
            value,
            http_only: http_only_int == 1,
        };
        if domains
            .iter()
            .any(|d| cookie.domain == *d || cookie.domain.ends_with(&format!(".{d}")))
        {
            out.push(cookie);
        }
    }
    Ok(out)
}

/// Read Firefox cookies from a copied `cookies.sqlite`, preferring the embedded
/// rusqlite and falling back to external `sqlite3`/`python` readers.
pub(crate) fn read_firefox_cookies(db_copy: &std::path::Path, domains: &[&str]) -> Vec<StoredCookie> {
    // 1) Embedded rusqlite (no external tool needed).
    if let Ok(cookies) = read_firefox_cookies_rusqlite(db_copy, domains)
        && !cookies.is_empty()
    {
        return cookies;
    }
    // 2) External fallback (sqlite3 CLI / python).
    if let Ok(rows) = sqlite_read_rows(
        db_copy,
        "host,name,value,path,COALESCE(expiry,0),isSecure,isHttpOnly",
        "moz_cookies",
    ) {
        let mut cookies: Vec<StoredCookie> = Vec::new();
        for row in rows {
            if row.len() != 7 || row[1].is_empty() {
                continue;
            }
            let Ok(expires) = row[4].parse::<i64>() else {
                continue;
            };
            let cookie = StoredCookie {
                encrypted_value: Vec::new(),
                domain: row[0].clone(),
                include_subdomains: true,
                path: row[3].clone(),
                secure: row[5] == "1",
                expires,
                name: row[1].clone(),
                value: row[2].clone(),
                http_only: row[6] == "1",
            };
            if domains
                .iter()
                .any(|d| cookie.domain == *d || cookie.domain.ends_with(&format!(".{d}")))
            {
                cookies.push(cookie);
            }
        }
        if !cookies.is_empty() {
            return cookies;
        }
    }
    Vec::new()
}

/// Extract cookies for `domains` from the most recent Firefox cookies.sqlite
/// (unencrypted SQLite, read from a copy so browser locks never matter).
///
/// Uses external readers instead of linking SQLite C code — keeps every
/// release target cross-compilable with zero C in the tree:
///   1. the `sqlite3` CLI, if present;
///   2. python3's stdlib `sqlite3` module otherwise.
/// Extract cookies for `domains` from the most recent Firefox cookies.sqlite
/// (unencrypted SQLite, read from a copy so browser locks never matter).
///
/// Uses external readers instead of linking SQLite C code — keeps every
/// release target cross-compilable with zero C in the tree:
///   1. the `sqlite3` CLI, if present;
///   2. python3's stdlib `sqlite3` module otherwise.
pub fn capture_firefox(sites: &[String], profile_name: &str) -> Result<(PathBuf, usize), String> {
    if sites.is_empty() {
        return Err("no networks selected".to_string());
    }
    let domains: Vec<&str> = sites
        .iter()
        .flat_map(|s| domains_for_site(s))
        .copied()
        .collect();
    let db = newest_firefox_cookie_db()
        .ok_or("no Firefox cookies.sqlite found (~/.mozilla/firefox/*/cookies.sqlite)")?;

    // Copy into a private, randomly-named temp directory (0o700) so other
    // users cannot guess or pre-create the path (symlink/TOCTOU hardening).
    let tmp_dir = tempfile::TempDir::new().map_err(|e| format!("create temp dir: {e}"))?;
    let tmp = tmp_dir.path().join("cookies.sqlite");
    std::fs::copy(&db, &tmp).map_err(|e| format!("copy cookies db: {e}"))?;
    crate::config::fs::restrict_perms(&tmp, false);

    let result = (|| {
        let cookies = read_firefox_cookies(&tmp, &domains);
        if cookies.is_empty() {
            return Err(format!(
                "no cookies found for {} in this Firefox session — open the \
                 site while logged in, then retry",
                domains.join(", ")
            ));
        }
        let count = cookies.len();
        let content = to_netscape_with_source(&cookies, "firefox", sites);
        let path = save_profile(profile_name, &content)?;
        Ok((path, count))
    })();

    // tmp lives inside tmp_dir, which is dropped here and cleans up.
    let _ = tmp_dir;
    result
}

// ─── Shared external SQLite reader ──────────────────────────────────────────

/// Shared external SQLite reader: runs `SELECT {columns} FROM {table}` and
/// returns TSV rows. Engine chain: sqlite3 CLI → python3 stdlib. Keeps the
/// tree C-free so every release target stays cross-compilable.
pub(crate) fn sqlite_read_rows(
    db_copy: &Path,
    columns_expr: &str,
    table: &str,
) -> Result<Vec<Vec<String>>, String> {
    let sql = format!("SELECT {columns_expr} FROM {table};");

    // 1) sqlite3 CLI.
    //
    // `-nocolumn` is NOT a valid sqlite3 option — the flag does not exist and
    // the CLI rejects it outright ("Error: unknown option: -nocolumn"). It was
    // passed here for years, so this branch could never succeed and the reader
    // silently depended on the python3 fallback; on a host without python3 the
    // user got "no cookies could be decrypted", blaming their cookies instead
    // of the missing tool. `-noheader` alone is the correct way to emit bare
    // rows.
    if let Ok(out) = std::process::Command::new("sqlite3")
        .arg("-noheader")
        .arg("-separator")
        .arg("\t")
        .arg(db_copy)
        .arg(&sql)
        .output()
        && out.status.success()
        && !out.stdout.is_empty()
    {
        return Ok(tsv_to_rows(&String::from_utf8_lossy(&out.stdout)));
    }

    // 2) python stdlib (sqlite3 ships with every CPython)
    let script = "import sqlite3,sys\n\
c = sqlite3.connect(sys.argv[1])\n\
[print(*r, sep='\t') for r in c.execute(sys.argv[2])]";
    for py in ["python3", "python"] {
        if let Ok(out) = std::process::Command::new(py)
            .arg("-c")
            .arg(script)
            .arg(db_copy)
            .arg(&sql)
            .output()
        {
            if out.status.success() {
                let text = String::from_utf8_lossy(&out.stdout).into_owned();
                if !text.trim().is_empty() {
                    return Ok(tsv_to_rows(&text));
                }
            }
            return Err(format!(
                "{py} reader failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }
    }

    Err(
        "cannot read the cookies database: neither 'sqlite3' nor 'python' is available\n  \
         help: install one of them (sqlite3 CLI or Python with sqlite3 module)\n  \
         note: this is a missing tool, not a decryption problem — the cookies on disk are fine"
            .to_string(),
    )
}

pub(crate) fn tsv_to_rows(text: &str) -> Vec<Vec<String>> {
    text.lines()
        .filter(|l| !l.is_empty())
        .map(|l| l.split('\t').map(String::from).collect())
        .collect()
}

