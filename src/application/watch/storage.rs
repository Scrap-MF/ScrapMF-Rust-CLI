//! Watch database upgrades and history. Names are reusable; IDs never are.
use super::{ResultRow, directory};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use std::fs::File;
use std::time::Duration;

const VERSION: i64 = 2;

pub(super) fn claim_due(db: &Connection, once: bool, slots: usize) -> Result<Vec<super::Monitor>> {
    // Keep idle polling read-only. Recheck eligibility under the write lock:
    // a user can pause or reschedule between the probe and the reservation.
    if !once && !db.prepare_cached(
        "SELECT EXISTS(SELECT 1 FROM monitors WHERE enabled AND started IS NULL AND due<=unixepoch())"
    )?.query_row([], |r| r.get::<_, bool>(0))? {
        return Ok(Vec::new());
    }
    let tx = rusqlite::Transaction::new_unchecked(db, TransactionBehavior::Immediate)?;
    let mut stmt = tx.prepare_cached(
        "SELECT id,name,source,kinds,notify FROM monitors
         WHERE enabled AND started IS NULL AND due<=unixepoch()
         AND (NOT ?1 OR id IN (SELECT id FROM initial_due))
         ORDER BY due,name LIMIT ?2",
    )?;
    let due = stmt
        .query_map(rusqlite::params![once, slots], |r| {
            Ok(super::Monitor {
                id: r.get(0)?,
                name: r.get(1)?,
                source: r.get(2)?,
                kinds: r.get(3)?,
                notify: super::Notification::from_code(r.get(4)?),
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    drop(stmt);
    for monitor in &due {
        if once {
            tx.execute("DELETE FROM initial_due WHERE id=?", [monitor.id])?;
        }
        tx.execute(
            "UPDATE monitors SET started=unixepoch() WHERE id=?",
            [monitor.id],
        )?;
    }
    tx.commit()?;
    Ok(due)
}

pub(super) fn scheduler_lock() -> Result<File> {
    let lock = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(directory()?.join("scheduler.lock"))?;
    fs2::FileExt::try_lock_exclusive(&lock).context("Watch is already running")?;
    Ok(lock)
}

pub fn open() -> Result<Connection> {
    let file = directory()?.join("watch.sqlite");
    let mut db = Connection::open(&file)?;
    crate::config::restrict_perms(&file, false);
    db.busy_timeout(Duration::from_secs(5))?;
    let version = db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))?;
    if version == VERSION {
        return Ok(db);
    }
    ensure!(
        (0..VERSION).contains(&version),
        "unsupported Watch schema {version}"
    );
    // Older schedulers insert history by column position. Do not change
    // that contract underneath a running process.
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let version = tx.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))?;
    if version == VERSION {
        tx.commit()?;
        return Ok(db);
    }
    ensure!(
        (0..VERSION).contains(&version),
        "unsupported Watch schema {version}"
    );
    let _lock = scheduler_lock().context("stop Watch before upgrading its database")?;
    if version == 0 {
        tx.execute_batch(
            "CREATE TABLE IF NOT EXISTS monitors(
                name TEXT PRIMARY KEY, source TEXT NOT NULL, kinds TEXT NOT NULL,
                interval_s INTEGER NOT NULL CHECK(interval_s>=60), notify INTEGER NOT NULL,
                enabled INTEGER NOT NULL DEFAULT 1, due INTEGER NOT NULL DEFAULT 0,
                started INTEGER);
             CREATE TABLE IF NOT EXISTS history(
                name TEXT NOT NULL, started INTEGER NOT NULL, finished INTEGER NOT NULL,
                status TEXT NOT NULL, completed INTEGER NOT NULL, failed INTEGER NOT NULL);
             ALTER TABLE history ADD COLUMN files INTEGER NOT NULL DEFAULT 0;
             ALTER TABLE history ADD COLUMN reason TEXT NOT NULL DEFAULT '';",
        )?;
    }
    // Never attribute a legacy row to a current monitor by name alone.
    tx.execute_batch(
        "CREATE TABLE monitors_v2(
            id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL UNIQUE,
            source TEXT NOT NULL, kinds TEXT NOT NULL,
            interval_s INTEGER NOT NULL CHECK(interval_s>=60), notify INTEGER NOT NULL,
            enabled INTEGER NOT NULL DEFAULT 1, due INTEGER NOT NULL DEFAULT 0,
            started INTEGER);
         INSERT INTO monitors_v2(name,source,kinds,interval_s,notify,enabled,due,started)
            SELECT name,source,kinds,interval_s,notify,enabled,due,started FROM monitors;
         DROP TABLE monitors;
         ALTER TABLE monitors_v2 RENAME TO monitors;
         ALTER TABLE history ADD COLUMN monitor_id INTEGER;
         CREATE INDEX IF NOT EXISTS history_name ON history(name,finished);
         CREATE INDEX history_monitor ON history(monitor_id,finished);
         CREATE INDEX history_finished ON history(finished);
         CREATE INDEX monitors_due ON monitors(due,name) WHERE enabled AND started IS NULL;
         CREATE INDEX monitors_running ON monitors(id) WHERE started IS NOT NULL;",
    )?;
    tx.pragma_update(None, "user_version", VERSION)?;
    tx.commit()?;
    Ok(db)
}

const HISTORY: &str = "SELECT datetime(finished,'unixepoch') || ' UTC  ' || name || '  ' ||
    status || '  ok=' || completed || ' failed=' || failed || ' files=' || files || ' ' || reason ||
    CASE WHEN monitor_id IS NULL THEN ' [legacy]' ELSE ' [#' || monitor_id || ']' END FROM history";

fn rows(db: &Connection, clause: &str, args: impl rusqlite::Params) -> Result<Vec<String>> {
    let mut stmt = db.prepare(&format!("{HISTORY} {clause} LIMIT 50"))?;
    Ok(stmt
        .query_map(args, |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

pub fn history(db: &Connection, name: Option<&str>) -> Result<Vec<String>> {
    let Some(name) = name else {
        return rows(db, "ORDER BY rowid DESC", []);
    };
    let id: Option<i64> = db
        .query_row("SELECT id FROM monitors WHERE name=?", [name], |r| r.get(0))
        .optional()?;
    match id {
        Some(id) => rows(
            db,
            "WHERE monitor_id=? ORDER BY finished DESC,rowid DESC",
            [id],
        ),
        None => archived_history(db, Some(name)),
    }
}

pub fn archived_history(db: &Connection, name: Option<&str>) -> Result<Vec<String>> {
    let archived = "NOT EXISTS(SELECT 1 FROM monitors WHERE monitors.id=history.monitor_id)";
    match name {
        Some(name) => rows(
            db,
            &format!("WHERE name=? AND {archived} ORDER BY finished DESC,rowid DESC"),
            [name],
        ),
        None => rows(db, &format!("WHERE {archived} ORDER BY rowid DESC"), []),
    }
}

pub(super) fn is_enabled(db: &Connection, id: i64) -> Result<bool> {
    Ok(
        db.query_row("SELECT enabled FROM monitors WHERE id=?", [id], |r| {
            r.get(0)
        })?,
    )
}

pub(super) fn paused_ids(db: &Connection) -> Result<Vec<i64>> {
    let mut stmt =
        db.prepare_cached("SELECT id FROM monitors WHERE started IS NOT NULL AND NOT enabled")?;
    Ok(stmt
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

pub(super) fn initialize_schedule(db: &Connection, once: bool) -> Result<()> {
    // Only the lock owner can recover interrupted cycles. Never replay missed ticks.
    let tx = db.unchecked_transaction()?;
    tx.execute("INSERT INTO history(name,started,finished,status,completed,failed,files,reason,monitor_id)
        SELECT name,started,unixepoch(),'interrupted',0,0,0,'scheduler stopped',id FROM monitors WHERE started IS NOT NULL", [])?;
    tx.execute(
        "UPDATE monitors SET started=NULL,due=unixepoch()+interval_s WHERE started IS NOT NULL",
        [],
    )?;
    tx.commit()?;
    // A bounded --once run must drain every initial batch without
    // re-running monitors that become due again while others finish.
    db.execute_batch(
        "DROP TABLE IF EXISTS temp.initial_due;
            CREATE TEMP TABLE initial_due(id INTEGER PRIMARY KEY);",
    )?;
    if once {
        db.execute(
            "INSERT INTO initial_due SELECT id FROM monitors
                WHERE enabled AND started IS NULL AND due<=unixepoch()",
            [],
        )?;
    }
    Ok(())
}
pub(super) fn finish(db: &Connection, id: i64, row: &ResultRow) -> Result<()> {
    let tx = db.unchecked_transaction()?;
    tx.execute(
        "INSERT INTO history(name,started,finished,status,completed,failed,files,reason,monitor_id)
         SELECT name,started,unixepoch(),?,?,?,?,?,id FROM monitors WHERE id=?",
        params![
            row.status,
            row.completed,
            row.failed,
            row.files,
            row.reason,
            id
        ],
    )?;
    tx.execute(
        "UPDATE monitors SET started=NULL, due=unixepoch()+interval_s WHERE id=?",
        [id],
    )?;
    tx.commit()?;
    Ok(())
}

pub fn prune(db: &Connection, days: u32) -> Result<usize> {
    ensure!(days > 0, "minimum retention is one day");
    Ok(db.execute(
        "DELETE FROM history WHERE finished < unixepoch()-?*86400",
        [days],
    )?)
}

pub fn set_enabled(db: &Connection, name: &str, enabled: bool) -> Result<()> {
    ensure!(
        db.execute(
            "UPDATE monitors SET enabled=? WHERE name=?",
            params![enabled, name]
        )? == 1,
        "unknown monitor"
    );
    Ok(())
}

pub fn remove(db: &Connection, name: &str) -> Result<()> {
    ensure!(
        db.execute(
            "DELETE FROM monitors WHERE name=? AND started IS NULL",
            [name]
        )? == 1,
        "unknown monitor or cycle still running"
    );
    Ok(())
}

pub fn list(db: &Connection) -> Result<Vec<(String, String)>> {
    let mut stmt = db.prepare(
        "SELECT name, source, interval_s,
        CASE WHEN NOT enabled THEN 'paused' WHEN started IS NOT NULL THEN 'running'
        WHEN due<=unixepoch() THEN 'due' ELSE datetime(due,'unixepoch') || ' UTC' END
        ,coalesce((SELECT datetime(finished,'unixepoch') || ' UTC ' || status || ' files=' || files
            FROM history h WHERE h.monitor_id=monitors.id ORDER BY finished DESC,rowid DESC LIMIT 1),'-')
        FROM monitors ORDER BY name",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get(0)?,
            format!(
                "{}  {}s  {}  last: {}",
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?
            ),
        ))
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}
