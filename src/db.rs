//! SQLite access: a small connection pool, schema initialization and helpers.

use std::path::Path;

use r2d2_sqlite::SqliteConnectionManager;
use rusqlite::{Connection, OptionalExtension, params};

use crate::error::AppError;

pub type Pool = r2d2::Pool<SqliteConnectionManager>;

// Versions 1 through 16 were development schemas. Keep this baseline distinct
// so neither an old binary nor a new one mistakes the other's database for its own.
const SCHEMA_VERSION: i64 = 17;

pub fn open(path: &Path) -> anyhow::Result<Pool> {
    let manager = SqliteConnectionManager::file(path).with_init(|c| {
        c.execute_batch(
            "PRAGMA foreign_keys = ON;
             PRAGMA busy_timeout = 5000;
             PRAGMA synchronous = NORMAL;",
        )
    });
    let pool = r2d2::Pool::builder().max_size(8).build(manager)?;
    let mut conn = pool.get()?;
    conn.query_row("PRAGMA journal_mode = WAL", [], |_| Ok(()))?;
    initialize_schema(&mut conn)?;
    Ok(pool)
}

pub(crate) fn initialize_schema(conn: &mut Connection) -> anyhow::Result<()> {
    let tx = write_tx(conn)?;
    let version: i64 = tx.pragma_query_value(None, "user_version", |r| r.get(0))?;
    if version != SCHEMA_VERSION {
        let empty: bool = tx.query_row("SELECT NOT EXISTS (SELECT 1 FROM sqlite_schema)", [], |r| r.get(0))?;
        anyhow::ensure!(
            version == 0 && empty,
            "unsupported prepaper database (schema version {version}, expected {SCHEMA_VERSION}); \
             configure a fresh database path or use a release compatible with the existing file"
        );
        tx.execute_batch(include_str!("schema.sql"))?;
        tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
    }
    tx.execute_batch(include_str!("timestamp/schema.sql"))?;
    tx.execute_batch(include_str!("passkeys.sql"))?;
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS contact_emails (
            user_id INTEGER PRIMARY KEY REFERENCES local_accounts(user_id) ON DELETE CASCADE,
            email TEXT NOT NULL CHECK(length(email) BETWEEN 1 AND 254),
            saved_at INTEGER NOT NULL
        );",
    )?;
    tx.commit()?;
    Ok(())
}

/// Run blocking database work on the blocking thread pool.
pub async fn run<T, F>(pool: &Pool, f: F) -> Result<T, AppError>
where
    T: Send + 'static,
    F: FnOnce(&mut Connection) -> Result<T, AppError> + Send + 'static,
{
    let pool = pool.clone();
    tokio::task::spawn_blocking(move || {
        let mut conn = pool.get().map_err(|e| AppError::Internal(e.into()))?;
        f(&mut conn)
    })
    .await
    .map_err(|e| AppError::Internal(e.into()))?
}

/// Start a write transaction that takes the write lock immediately, avoiding
/// lock-upgrade deadlocks between concurrent writers.
pub fn write_tx(conn: &mut Connection) -> rusqlite::Result<rusqlite::Transaction<'_>> {
    conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
}

pub fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

pub fn meta_get(conn: &Connection, key: &str) -> rusqlite::Result<Option<String>> {
    conn.query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0)).optional()
}

pub fn meta_set(conn: &Connection, key: &str, value: &str) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO meta (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![key, value],
    )?;
    Ok(())
}

/// Record an entry in the account holder's private activity log.
pub fn activity(conn: &Connection, user_id: i64, action: &str, detail: &str) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO activity (user_id, action, detail, created_at) VALUES (?1, ?2, ?3, ?4)",
        params![user_id, action, detail, now()],
    )?;
    Ok(())
}

/// Delete blobs that are no longer referenced by any draft or version.
pub fn gc_blobs(conn: &Connection) -> rusqlite::Result<usize> {
    conn.execute(
        "DELETE FROM blobs WHERE hash NOT IN (SELECT blob_hash FROM draft_figures)
           AND hash NOT IN (SELECT blob_hash FROM version_figures)",
        [],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initialization_preserves_existing_data_and_refuses_incompatible_databases() {
        let mut c = Connection::open_in_memory().unwrap();
        initialize_schema(&mut c).unwrap();
        meta_set(&c, "sentinel", "present").unwrap();
        initialize_schema(&mut c).unwrap();
        for version in [0, 1, SCHEMA_VERSION - 1, SCHEMA_VERSION + 1] {
            c.pragma_update(None, "user_version", version).unwrap();
            assert!(initialize_schema(&mut c).is_err());
            assert_eq!(meta_get(&c, "sentinel").unwrap().as_deref(), Some("present"));
            assert_eq!(c.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0)).unwrap(), version);
        }
    }
}
