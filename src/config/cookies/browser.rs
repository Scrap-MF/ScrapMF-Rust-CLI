//! Browser capture, platform key recovery and session metadata.
//!
//! Storage lives at `~/.config/scrapmf/cookies/<name>.txt` in the classic
//! Mozilla/Netscape format that gallery-dl consumes via `--cookies`. Files are
//! credentials (account access!) — always written 0600 and never logged.
//!
//! Chromium-family browsers encrypt cookie values (v10 legacy / v11 current):
//! the decryption key comes from the desktop keyring (schema v2 stores it
//! base64-encoded; v1/legacy use "peanuts") and is derived with PBKDF2-SHA1.
//! `capture_chromium` tries every candidate key against the first encrypted
//! cookie and keeps whichever validates.

use super::metadata::{domains_for_site, parse_source_metadata};
#[cfg(test)]
use super::profiles::{delete_profile_at, sanitize_name};
#[cfg(test)]
use super::{AUTO_PROFILE_PREFIX, parse_netscape};
use super::{StoredCookie, profile_path, save_profile, to_netscape_with_source};
#[cfg(test)]
use super::{resolve_session, to_netscape};
use std::path::{Path, PathBuf};

// ─── Site domains ───────────────────────────────────────────────────────────

// ─── Storage ────────────────────────────────────────────────────────────────

pub(crate) fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

// ─── Netscape format ────────────────────────────────────────────────────────

// ─── Source metadata (embedded as a comment line) ───────────────────────────

// ─── Firefox capture ────────────────────────────────────────────────────────

fn newest_firefox_cookie_db() -> Option<PathBuf> {
    let channel = crate::browsers::resolve_channel("firefox")?;
    crate::browsers::find_cookie_db(channel, "cookies.sqlite").map(|database| database.path)
}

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
        let rows = sqlite_read_rows(
            &tmp,
            "host,name,value,path,COALESCE(expiry,0),isSecure,isHttpOnly",
            "moz_cookies",
        )?;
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

// ─── Refresh ────────────────────────────────────────────────────────────────

/// Result of refreshing an existing profile.
pub enum Refresh {
    /// Re-captured automatically from the stored origin.
    Done { path: PathBuf, count: usize },
    /// No source metadata (manual import) — user must paste a fresh export
    /// via $EDITOR.
    ManualImportRequired,
}

/// Re-capture an existing profile using its embedded origin metadata.
/// Keeps the SAME name, so accounts referencing it keep working untouched.
pub fn refresh_profile(name: &str) -> Result<Refresh, String> {
    let path = profile_path(name).ok_or("invalid profile name")?;
    let content =
        std::fs::read_to_string(&path).map_err(|e| format!("read profile '{name}': {e}"))?;

    match parse_source_metadata(&content) {
        Some(meta) if !meta.networks.is_empty() => {
            let res = if meta.browser.eq_ignore_ascii_case("firefox") {
                capture_firefox(&meta.networks, name)
            } else {
                super::chromium::capture_chromium(&meta.browser, &meta.networks, name)
            };
            res.map(|(path, count)| Refresh::Done { path, count })
        }
        _ => Ok(Refresh::ManualImportRequired),
    }
}

/// Shared external SQLite reader: runs `SELECT {columns} FROM {table}` and
/// returns TSV rows. Engine chain: sqlite3 CLI → python3 stdlib. Keeps the
/// tree C-free so every release target stays cross-compilable.
pub(super) fn sqlite_read_rows(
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

pub(super) fn tsv_to_rows(text: &str) -> Vec<Vec<String>> {
    text.lines()
        .filter(|l| !l.is_empty())
        .map(|l| l.split('\t').map(String::from).collect())
        .collect()
}

// ─── Chromium-family capture (Brave/Chrome/Chromium/Edge/Vivaldi/Opera) ─────
#[cfg(test)]
pub(super) use super::chromium::{
    chromium_candidate_keys, chromium_paths, chromium_time_to_unix, decrypt_chromium_blob,
};

#[cfg(test)]
include!("browser_tests.rs");
