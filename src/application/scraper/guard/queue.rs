//! A ticket exists only while its owner waits for the OS session lock.
//! No URLs or credentials are needed to order waiters. A dead owner's
//! file lock is released by the kernel, even after SIGKILL.
use super::{Connection, Path, Result, private_file};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

pub(super) fn wait(abort: &AtomicBool, remaining: Duration) -> Result<()> {
    if abort.load(Ordering::Relaxed) {
        return Err(crate::error::ScrapmfError::Aborted.into());
    }
    if !remaining.is_zero() {
        std::thread::sleep(remaining.min(Duration::from_millis(100)));
    }
    Ok(())
}

fn try_lock(file: &std::fs::File) -> Result<bool> {
    match fs2::FileExt::try_lock_exclusive(file) {
        Ok(()) => Ok(true),
        Err(e) if e.raw_os_error() == fs2::lock_contended_error().raw_os_error() => Ok(false),
        Err(e) => Err(e.into()),
    }
}

struct Ticket<'a> {
    db: &'a Connection,
    number: i64,
    path: std::path::PathBuf,
    _owner: std::fs::File,
}

impl Drop for Ticket<'_> {
    fn drop(&mut self) {
        let _ = self
            .db
            .execute("DELETE FROM waiters WHERE ticket=?1", [self.number]);
        let _ = std::fs::remove_file(&self.path);
    }
}

pub(super) fn acquire(
    db: &Connection,
    dir: &Path,
    id: &str,
    site: &str,
    lock: &std::fs::File,
    queued: bool,
    abort: &AtomicBool,
) -> Result<()> {
    // Publish the ticket only after locking its liveness marker.
    let tx = db.unchecked_transaction()?;
    tx.execute("INSERT INTO waiters(id) VALUES (?1)", [id])?;
    let number = tx.last_insert_rowid();
    let path = dir.join(format!("wait-{number}"));
    let owner = private_file(&path)?;
    fs2::FileExt::try_lock_exclusive(&owner)?;
    tx.commit()?;
    let _ticket = Ticket {
        db,
        number,
        path,
        _owner: owner,
    };
    loop {
        let first: i64 = db.query_row(
            "SELECT ticket FROM waiters WHERE id=?1 ORDER BY ticket LIMIT 1",
            [id],
            |row| row.get(0),
        )?;
        if first == number {
            if try_lock(lock)? {
                return Ok(());
            }
        } else {
            let stale = dir.join(format!("wait-{first}"));
            let marker = private_file(&stale)?;
            if try_lock(&marker)? {
                db.execute("DELETE FROM waiters WHERE ticket=?1", [first])?;
                let _ = std::fs::remove_file(stale);
                continue;
            }
        }
        anyhow::ensure!(
            queued,
            "{site} session already in use; refusing concurrent scrape"
        );
        wait(abort, Duration::from_millis(100))?;
    }
}
