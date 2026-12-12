//! Durable per-version DFN requests. One worker, no database lock during I/O.
mod protocol;
mod receipt;

use std::time::Duration;

use rusqlite::{Connection, OptionalExtension, Transaction, params};

use crate::error::AppResult;
use crate::{config::Config, db, papers::SubmitOutcome, web::AppState};
use protocol::{Failure, Stamp};
pub use receipt::{download, receipt_filename};

// Pending work survives a restart. Never hand a demo queue to the real
// service or let a development worker fulfill a real request.
pub fn check_mode(c: &Connection, cfg: &Config) -> anyhow::Result<()> {
    let simulated = db::meta_get(c, "mock_timestamps")?.is_some();
    if cfg.is_dev() {
        anyhow::ensure!(
            simulated || !c.query_row("SELECT EXISTS(SELECT 1 FROM timestamps)", [], |r| r.get::<_, bool>(0))?,
            "a database containing DFN requests cannot be used in dev mode"
        );
    } else {
        anyhow::ensure!(!simulated, "a database used for simulated timestamps requires dev mode");
    }
    Ok(())
}

/// Called in the same transaction as the submission. A replacement has its
/// own choice. Metadata-only edits leave the existing version untouched.
pub fn submitted(
    tx: &Transaction<'_>,
    outcome: &SubmitOutcome,
    requested: bool,
    cfg: &Config,
) -> rusqlite::Result<()> {
    let pid = match outcome {
        SubmitOutcome::Created { paper_id } | SubmitOutcome::Versioned { paper_id } => *paper_id,
        SubmitOutcome::MetaOnly { .. } => return Ok(()),
    };
    let vid: i64 = tx.query_row(
        "SELECT id FROM paper_versions WHERE paper_id = ?1
        AND announced_at IS NULL ORDER BY version DESC LIMIT 1",
        [pid],
        |r| r.get(0),
    )?;
    tx.execute("DELETE FROM timestamps WHERE version_id = ?1", [vid])?;
    if requested && cfg.timestamps_enabled() {
        if cfg.is_dev() {
            db::meta_set(tx, "mock_timestamps", "1")?;
        }
        tx.execute("INSERT INTO timestamps(version_id) VALUES (?1)", [vid])?;
    }
    Ok(())
}

pub struct Status {
    pub id: String,
    pub at: Option<i64>,
    pub blocked: bool,
}

pub fn for_paper(c: &Connection, pid: i64) -> rusqlite::Result<std::collections::HashMap<i64, Status>> {
    c.prepare(
        "SELECT t.version_id, t.receipt_id, t.stamped_at, t.next_attempt IS NULL AND t.response IS NULL
        FROM timestamps t JOIN paper_versions v ON t.version_id = v.id WHERE v.paper_id = ?1",
    )?
    .query_map([pid], |r| {
        Ok((
            r.get(0)?,
            Status {
                id: r.get(1)?,
                at: r.get(2)?,
                blocked: r.get(3)?,
            },
        ))
    })?
    .collect()
}

pub fn alerts(c: &Connection, now: i64) -> rusqlite::Result<Vec<(String, i64)>> {
    c.prepare(
        "SELECT coalesce(failure, 'Timestamp overdue'), count(*) FROM timestamps
        WHERE response IS NULL AND (next_attempt IS NULL OR queued_at <= ?1) GROUP BY failure",
    )?
    .query_map([now - 3600], |r| Ok((r.get(0)?, r.get(1)?)))?
    .collect()
}

struct Job {
    id: String,
    imprint: String,
    attempts: i64,
}

fn due(c: &mut Connection, now: i64) -> AppResult<Option<Job>> {
    let tx = db::write_tx(c)?;
    let row = tx
        .query_row(
            "SELECT version_id, receipt_id, attempts FROM timestamps
        WHERE next_attempt <= ?1 ORDER BY next_attempt, version_id LIMIT 1",
            [now],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?)),
        )
        .optional()?;
    let Some((vid, id, attempts)) = row else {
        return Ok(None);
    };
    let imprint = match receipt::Files::load(&tx, vid, &id) {
        Ok(files) => files.imprint(),
        Err(_) => {
            // An unreadable version must not block other requests.
            tx.execute("UPDATE timestamps SET failure='Cannot assemble timestamp files', next_attempt=NULL WHERE receipt_id=?1", [&id])?;
            tx.commit()?;
            tracing::error!("could not assemble a timestamp receipt");
            return Ok(None);
        }
    };
    // Recover a request interrupted by a restart without waiting for the
    // normal retry interval. Only the matching generation can finish it.
    tx.execute(
        "UPDATE timestamps SET next_attempt = ?1 WHERE receipt_id = ?2",
        params![now + 60, id],
    )?;
    tx.commit()?;
    Ok(Some(Job { id, imprint, attempts }))
}

fn finish(c: &Connection, job: Job, result: Result<Stamp, Failure>, now: i64) -> rusqlite::Result<()> {
    match result {
        Ok(stamp) => {
            c.execute(
                "UPDATE timestamps SET stamped_at = ?1, imprint = ?2, response = ?3,
                next_attempt = NULL, failure = NULL, attempts = attempts + 1
                WHERE receipt_id = ?4 AND attempts = ?5 AND response IS NULL",
                params![stamp.at, job.imprint, stamp.response, job.id, job.attempts],
            )?;
        }
        Err(failure) => {
            let delay = [30, 120, 600, 3600]
                .get(job.attempts as usize)
                .copied()
                .unwrap_or(21600);
            let retry = (failure == Failure::Temporary).then_some(now + delay);
            let changed = c.execute(
                "UPDATE timestamps SET attempts = attempts + 1,
                failure = ?1, next_attempt = ?2 WHERE receipt_id = ?3 AND attempts = ?4 AND response IS NULL",
                params![failure.label(), retry, job.id, job.attempts],
            )?;
            if changed == 1 && (retry.is_none() || job.attempts >= 4) {
                tracing::error!(
                    reason = failure.label(),
                    "Review the independent timestamp failure in /admin"
                );
            }
        }
    }
    Ok(())
}

async fn process(st: &AppState) -> AppResult<bool> {
    let Some(job) = db::run(&st.db, |c| due(c, db::now())).await? else {
        return Ok(false);
    };
    let result = if st.cfg.is_dev() {
        let at = db::now();
        let response = format!(
            "Simulated timestamp for development only. No DFN request or signature.\n\
             Local server time (UTC) {}\nSHA-256 of receipt.txt {}\n\n\
             To check the files, run this beside receipt.txt\n\
             shasum -a 256 -c receipt.txt\n",
            crate::util::ts(at).to_rfc3339(),
            job.imprint
        )
        .into_bytes();
        Ok(Stamp { at, response })
    } else {
        protocol::request(&st.http, job.imprint.clone()).await
    };
    db::run(&st.db, move |c| Ok(finish(c, job, result, db::now())?)).await?;
    Ok(true)
}

pub fn start(st: &AppState) {
    if !st.cfg.timestamps_enabled() {
        return;
    }
    let st = st.clone();
    tokio::spawn(async move {
        loop {
            match process(&st).await {
                Ok(true) => continue,
                Ok(false) => (),
                Err(_) => tracing::error!("could not process the timestamp queue"),
            }
            tokio::select! {
                _ = st.timestamp_notify.notified() => (),
                _ = tokio::time::sleep(Duration::from_secs(5)) => (),
            }
        }
    });
}

#[cfg(test)]
mod tests;
