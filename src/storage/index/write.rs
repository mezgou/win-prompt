//! Acknowledged facts, gaps and next safe checkpoint always share one transaction.

use std::time::Duration;

use rusqlite::{Transaction, params};

use super::prune::{promote, retained};
use super::query::StoredFact;
use super::{DAY_MS, Index, lookup, timed_commit, validate_meta};
use crate::domain::usage::{
    Batch, Checkpoint, Digest, Fact, Gap, HistoryError, RETENTION_MS, ScanState,
};

pub(crate) struct Update<'a> {
    pub(crate) source: Digest,
    pub(crate) previous: Option<Checkpoint>,
    pub(crate) next: Checkpoint,
    pub(crate) batch: &'a Batch,
    pub(crate) now_ms: i64,
}

#[derive(Default)]
pub(crate) struct Delta {
    pub(crate) added: Vec<Fact>,
    pub(crate) corrected: bool,
    pub(crate) gaps_changed: bool,
    pub(crate) commit_time: Duration,
}

impl Index {
    /// None means the source was superseded or cancellation arrived before commit.
    pub(crate) fn commit(
        &mut self,
        update: Update<'_>,
        cancelled: &impl Fn() -> bool,
    ) -> Result<Option<Delta>, HistoryError> {
        let tx = self.db.transaction()?;
        validate_meta(&tx, &self.scope)?;
        let previous = lookup(&tx, update.source)?.map(|(checkpoint, _)| checkpoint);
        if previous != update.previous {
            return Ok(None);
        }

        let floor = update.now_ms.saturating_sub(RETENTION_MS);
        save_source(&tx, &update)?;
        let mut delta = insert_facts(&tx, update.batch, floor)?;
        delta.gaps_changed |= save_issues(&tx, &update, floor)?;
        let old_state = previous.map_or(ScanState::Complete, |old| old.state);
        delta.gaps_changed |= old_state != update.next.state;
        if cancelled() {
            return Ok(None);
        }

        delta.commit_time = timed_commit(tx)?;
        Ok(Some(delta))
    }
}

fn save_source(tx: &Transaction<'_>, update: &Update<'_>) -> Result<(), HistoryError> {
    let next = update.next;
    let state = match next.state {
        ScanState::Reading => "reading",
        ScanState::Complete => "complete",
        ScanState::PendingLine => "pending",
        ScanState::Unreadable | ScanState::Damaged => "damaged",
    };

    tx.execute(
        "INSERT INTO source
         (key,generation,archive,byte_length,modified,committed,boundary,state,seen)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)
         ON CONFLICT(key) DO UPDATE SET generation=excluded.generation,archive=excluded.archive,
          byte_length=excluded.byte_length,modified=excluded.modified,committed=excluded.committed,
          boundary=excluded.boundary,state=excluded.state,seen=excluded.seen",
        params![
            update.source,
            next.generation,
            next.stamp.compressed,
            next.stamp.length,
            next.stamp.modified,
            next.offset,
            next.boundary,
            state,
            update.now_ms
        ],
    )?;

    Ok(())
}

fn insert_facts(tx: &Transaction<'_>, batch: &Batch, floor: i64) -> Result<Delta, HistoryError> {
    let mut insert = tx.prepare_cached(
        "INSERT INTO fact
         (response,at_ms,attribution,model,input,reads,writes,output,reasoning,total,conflict)
         VALUES (?1,?2,0,?3,?4,?5,?6,?7,?8,?9,0) ON CONFLICT(response) DO NOTHING",
    )?;
    // One response can resolve an arbitrary number of diagnostics. Mark the
    // projection dirty here and discard obsolete rows in the paged query.
    let mut resolved = tx.prepare_cached(
        "SELECT EXISTS(SELECT 1 FROM gap WHERE length(related)>0 AND related=?1)",
    )?;
    let mut delta = Delta::default();

    for fact in &batch.facts {
        if fact.at_ms < floor {
            continue;
        }
        let c = fact.counts;
        if !c.valid() || fact.at_ms < 0 {
            return Err(HistoryError::Unavailable);
        }

        let written = insert.execute(params![
            fact.response,
            fact.at_ms,
            fact.model,
            c.input,
            c.reads,
            c.writes,
            c.output,
            c.reasoning,
            c.total
        ])?;
        if written == 1 {
            delta.gaps_changed |= resolved.query_row([fact.response], |r| r.get::<_, bool>(0))?;
            delta.added.push(*fact);
        } else {
            delta.corrected |= reconcile_duplicate(tx, fact, floor)?;
        }
    }

    Ok(delta)
}

fn reconcile_duplicate(
    tx: &Transaction<'_>,
    fact: &Fact,
    floor: i64,
) -> Result<bool, HistoryError> {
    let mut lookup = tx.prepare_cached(
        "SELECT response,at_ms,attribution,model,input,reads,writes,output,
                reasoning,total,conflict
         FROM fact WHERE response=?1",
    )?;
    let mut old = lookup.query_row([fact.response], StoredFact::read)?;

    // An append can beat retention maintenance to this response. Keep only
    // retained evidence, leaving expired timestamps for the paged requery.
    let expired = old.fact.at_ms < floor;
    if expired {
        let Some((at, ambiguous)) = retained(tx, fact.response, floor)? else {
            let c = fact.counts;
            tx.prepare_cached(
                "UPDATE fact SET at_ms=?1,attribution=0,model=?2,input=?3,reads=?4,writes=?5,
                 output=?6,reasoning=?7,total=?8,conflict=0 WHERE response=?9",
            )?
            .execute(params![
                fact.at_ms,
                fact.model,
                c.input,
                c.reads,
                c.writes,
                c.output,
                c.reasoning,
                c.total,
                fact.response,
            ])?;
            return Ok(true);
        };

        promote(tx, fact.response, at, ambiguous)?;
        old.fact.at_ms = at;
        old.attribution = ambiguous;
    }

    let conflict = old.conflict || old.fact.counts != fact.counts || old.fact.model != fact.model;
    let earliest = fact.at_ms.min(old.fact.at_ms);
    let different = fact.at_ms != old.fact.at_ms;
    let attribution = old.attribution || different;

    // When a copy predates the accepted record, its former timestamp becomes an alternate.
    let mut additional_time = false;
    if different {
        let later = fact.at_ms.max(old.fact.at_ms);
        additional_time = tx
            .prepare_cached(
                "INSERT INTO alternate_time(response,at_ms)
                 VALUES (?1,?2) ON CONFLICT DO NOTHING",
            )?
            .execute(params![fact.response, later])?
            != 0;
    }

    if earliest == old.fact.at_ms && attribution == old.attribution && conflict == old.conflict {
        return Ok(expired || additional_time);
    }

    tx.execute(
        "UPDATE fact SET at_ms=?1,attribution=?2,conflict=?3 WHERE response=?4",
        params![earliest, attribution, conflict, fact.response],
    )?;
    Ok(true)
}

fn observed_days(
    tx: &Transaction<'_>,
    update: &Update<'_>,
    floor: i64,
) -> Result<bool, HistoryError> {
    let source = update.source;
    let generation = update.next.generation;
    let mut remember = tx.prepare_cached(
        "INSERT INTO source_day(source_key,generation,day_ms)
         VALUES (?1,?2,?3) ON CONFLICT DO NOTHING",
    )?;
    let mut changed = false;
    let mut last_day = None;

    for fact in &update.batch.facts {
        if fact.at_ms < floor {
            continue;
        }

        let day_ms = fact.at_ms - fact.at_ms.rem_euclid(DAY_MS);
        if last_day == Some(day_ms) {
            continue;
        }
        last_day = Some(day_ms);

        if remember.execute(params![source, generation, day_ms])? != 0 {
            changed |= tx
                .prepare_cached(
                    "SELECT EXISTS(SELECT 1 FROM gap WHERE source_key=?1 AND generation=?2
                 AND reason='legacy' AND at_ms >= ?3 AND at_ms < ?4)",
                )?
                .query_row(
                    params![source, generation, day_ms, day_ms.saturating_add(DAY_MS)],
                    |r| r.get::<_, bool>(0),
                )?;
        }
    }

    Ok(changed)
}

fn save_issues(
    tx: &Transaction<'_>,
    update: &Update<'_>,
    floor: i64,
) -> Result<bool, HistoryError> {
    let mut changed = observed_days(tx, update, floor)?;
    let source = update.source;
    let generation = update.next.generation;
    let mut typed = tx.prepare_cached(
        "SELECT EXISTS(SELECT 1 FROM source_day
         WHERE source_key=?1 AND generation=?2 AND day_ms=?3)",
    )?;
    let mut record = tx.prepare_cached(
        "INSERT INTO gap(source_key,generation,reason,at_ms,related,occurrences)
         VALUES (?1,?2,?3,?4,?5,1) ON CONFLICT DO UPDATE SET occurrences=occurrences+1",
    )?;

    for issue in &update.batch.issues {
        if let Some(at) = issue.at_ms {
            if at < floor {
                continue;
            }

            if issue.reason == Gap::Legacy {
                let day_ms = at - at.rem_euclid(DAY_MS);
                if typed.query_row(params![source, generation, day_ms], |r| r.get::<_, bool>(0))? {
                    continue;
                }
            }
        }

        let code = match issue.reason {
            Gap::InvalidRecord => "invalid",
            Gap::Oversize => "oversize",
            Gap::Legacy => "legacy",
            Gap::Unmatched => "unmatched",
            Gap::Archive => "archive",
            Gap::Unreadable => "unreadable",
            _ => return Err(HistoryError::Unavailable),
        };
        let related = issue.reference.as_ref().map_or(&[][..], |id| id.as_slice());
        if let Some(reference) = issue.reference {
            let matched: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM fact WHERE response=?1)",
                [reference],
                |row| row.get(0),
            )?;
            if matched {
                continue;
            }
        }

        changed |= record.execute(params![
            source,
            generation,
            code,
            issue.at_ms.unwrap_or(-1),
            related
        ])? != 0;
    }

    // A clean end of the compressed stream resolves a temporary read
    // failure even if its last JSONL record is still incomplete.
    if update.next.stamp.compressed
        && matches!(
            update.next.state,
            ScanState::Complete | ScanState::PendingLine
        )
    {
        changed |= tx
            .prepare_cached(
                "DELETE FROM gap WHERE source_key=?1 AND generation=?2
                 AND reason='unreadable' AND at_ms=-1 AND related=x''",
            )?
            .execute(params![source, generation])?
            != 0;
    }

    // Replace old evidence only after a clean end. The query checks this
    // durable generation boundary again if the process exits before cleanup.
    if update.next.state == ScanState::Complete
        && update
            .previous
            .is_some_and(|old| old.generation < generation)
    {
        changed = true;
    }

    Ok(changed)
}
