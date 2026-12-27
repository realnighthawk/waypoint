//! Pilot's database: one SQLite file, compiled in, so every flavour carries its own store (ADR 0003, 6a).

use std::path::Path;

use anyhow::Context;
use sqlx::{
    SqlitePool,
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqliteSynchronous},
};

pub type Db = SqlitePool;

/// Opens the database at `path`, made if missing (its folder too), and migrates it.
pub async fn open(path: &Path) -> anyhow::Result<Db> {
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    // A write-ahead log lets requests read while a link writes. FULL: a notice acknowledged to its engine must survive a power cut.
    let options = SqliteConnectOptions::new()
        .filename(path)
        .create_if_missing(true)
        .foreign_keys(true)
        .journal_mode(SqliteJournalMode::Wal)
        .synchronous(SqliteSynchronous::Full);
    let db = SqlitePool::connect_with(options).await.with_context(|| format!("opening {}", path.display()))?;
    sqlx::migrate!().run(&db).await.context("migrating")?;
    Ok(db)
}

/// A transaction that writes, holding the write lock from its start. A deferred one that reads first fails at once with "database is
/// locked", without waiting, once another has written meanwhile: as when a device's connections open together, or another of the device's
/// processes (a phone's app and its extension) writes. Taken first, the lock is waited for as any other is.
pub async fn writing(db: &Db) -> sqlx::Result<sqlx::Transaction<'static, sqlx::Sqlite>> {
    db.begin_with("BEGIN IMMEDIATE").await
}
