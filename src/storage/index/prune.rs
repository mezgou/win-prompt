//! Bound a retention pass by all changed rows, including children of foreign keys.

use std::time::Duration;

use rusqlite::{Transaction, params};

use super::{DAY_MS, Index, PAGE, timed_commit, validate_meta};
use crate::domain::usage::{Digest, HistoryError, RETENTION_MS};

pub(crate) struct Pruning {
    pub(crate) more: bool,
    pub(crate) promoted: bool,
    pub(crate) full_fact_page: bool,
    pub(crate) commit_time: Duration,
}

impl Index {
    /// Expire dated evidence even when discovery could not read some sources.
    pub(crate) fn prune(
        &mut self,
        before: i64,
        complete: bool,
        max_changes: usize,
    ) -> Result<Pruning, HistoryError> {
        // A missing file may have returned during a previous slice. Publish its
        // new observation before testing whether its checkpoint has expired.
        if complete && !self.touches.is_empty() {
            self.flush_seen(before.saturating_add(RETENTION_MS))?;
            return Ok(Pruning {
                more: true,
                promoted: false,
                full_fact_page: false,
                commit_time: Duration::ZERO,
            });
        }

        let tx = self.db.transaction()?;
        validate_meta(&tx, &self.scope)?;
        // Promoting a retained timestamp needs two changes in the same transaction.
        let mut left = max_changes.clamp(2, PAGE);
        let promoted = expire_facts(&tx, before, &mut left)?;
        let full_fact_page = left == 0;

        if left > 0 {
            left -= tx.execute(
                "DELETE FROM gap WHERE rowid IN
                 (SELECT rowid FROM gap WHERE at_ms >= 0 AND at_ms < ?1 LIMIT ?2)",
                params![before, left],
            )?;
        }
        if left > 0 {
            left -= tx.execute(
                "DELETE FROM source_day WHERE (source_key,generation,day_ms) IN
                 (SELECT source_key,generation,day_ms FROM source_day WHERE day_ms < ?1 LIMIT ?2)",
                params![before.saturating_sub(before.rem_euclid(DAY_MS)), left],
            )?;
        }
        if complete && left > 0 {
            expire_sources(&tx, before, &mut left)?;
        }
        let commit_time = timed_commit(tx)?;

        Ok(Pruning {
            more: left == 0,
            promoted,
            full_fact_page,
            commit_time,
        })
    }
}

/// A later copy can be the earliest remaining evidence after the retention window moves.
pub(super) fn retained(
    tx: &Transaction<'_>,
    response: Digest,
    floor: i64,
) -> Result<Option<(i64, bool)>, HistoryError> {
    let mut statement = tx.prepare_cached(
        "SELECT at_ms FROM alternate_time
         WHERE response=?1 AND at_ms>=?2 ORDER BY at_ms LIMIT 2",
    )?;
    let mut rows = statement.query(params![response, floor])?;
    let Some(row) = rows.next()? else {
        return Ok(None);
    };
    let next = row.get(0)?;

    Ok(Some((next, rows.next()?.is_some())))
}

pub(super) fn promote(
    tx: &Transaction<'_>,
    response: Digest,
    at: i64,
    ambiguous: bool,
) -> Result<(), HistoryError> {
    // A conflicting response stays quarantined. Timestamps alone cannot resolve its counters.
    tx.prepare_cached("DELETE FROM alternate_time WHERE response=?1 AND at_ms=?2")?
        .execute(params![response, at])?;
    tx.prepare_cached("UPDATE fact SET at_ms=?1,attribution=?2 WHERE response=?3")?
        .execute(params![at, ambiguous, response])?;

    Ok(())
}

fn expire_facts(tx: &Transaction<'_>, before: i64, left: &mut usize) -> Result<bool, HistoryError> {
    let candidates: Vec<Digest> = tx
        .prepare_cached(
            "SELECT response FROM fact WHERE at_ms < ?1 ORDER BY at_ms,response LIMIT ?2",
        )?
        .query_map(params![before, *left], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    let mut remove = tx.prepare_cached(
        "DELETE FROM fact WHERE response=?1
         AND NOT EXISTS(SELECT 1 FROM alternate_time WHERE response=?1)",
    )?;
    let mut expire = tx.prepare_cached(
        "DELETE FROM alternate_time WHERE rowid IN
         (SELECT rowid FROM alternate_time WHERE response=?1 AND at_ms < ?2 LIMIT ?3)",
    )?;
    let mut promoted = false;

    for response in candidates {
        if *left == 0 {
            break;
        }
        if remove.execute([response])? == 1 {
            *left -= 1;
            continue;
        }

        *left -= expire.execute(params![response, before, *left])?;
        if *left == 0 {
            break;
        }

        if let Some((at, ambiguous)) = retained(tx, response, before)? {
            if *left < 2 {
                *left = 0;
                break;
            }
            promote(tx, response, at, ambiguous)?;
            promoted = true;
            *left -= 2;
        } else {
            *left -= remove.execute([response])?;
        }
    }

    Ok(promoted)
}

fn expire_sources(tx: &Transaction<'_>, before: i64, left: &mut usize) -> Result<(), HistoryError> {
    let candidates: Vec<Digest> = tx
        .prepare_cached("SELECT key FROM source WHERE seen < ?1 ORDER BY seen,key LIMIT ?2")?
        .query_map(params![before, *left], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    let mut remove = tx.prepare_cached(
        "DELETE FROM source WHERE key=?1
         AND NOT EXISTS(SELECT 1 FROM gap WHERE source_key=?1)
         AND NOT EXISTS(SELECT 1 FROM source_day WHERE source_key=?1)",
    )?;

    for key in candidates {
        if *left == 0 {
            break;
        }
        if remove.execute([key])? == 1 {
            *left -= 1;
            continue;
        }

        // If a file returns after a partial purge, replay it from the beginning.
        // Reading also marks coverage incomplete after a crash between transactions.
        *left -= tx
            .prepare_cached(
                "UPDATE source SET committed=0,state='reading'
                 WHERE key=?1 AND (state!='reading' OR committed!=0)",
            )?
            .execute([key])?;
        if *left > 0 {
            *left -= tx
                .prepare_cached(
                    "DELETE FROM gap WHERE rowid IN
                     (SELECT rowid FROM gap WHERE source_key=?1 LIMIT ?2)",
                )?
                .execute(params![key, *left])?;
        }
        if *left > 0 {
            *left -= tx
                .prepare_cached(
                    "DELETE FROM source_day WHERE (source_key,generation,day_ms) IN
                     (SELECT source_key,generation,day_ms FROM source_day
                      WHERE source_key=?1 LIMIT ?2)",
                )?
                .execute(params![key, *left])?;
        }
        if *left > 0 {
            *left -= remove.execute([key])?;
        }
    }

    Ok(())
}
