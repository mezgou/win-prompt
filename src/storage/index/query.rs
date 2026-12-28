//! Keyset paging lets a long query yield without pinning a connection or a read transaction.

use rusqlite::{Connection, Error, Row, params};

use super::{DAY_MS, Index, PAGE, validate_meta};
use crate::domain::usage::{Counters, Digest, Fact, Gap, HistoryError};

pub(crate) struct StoredFact {
    pub(crate) fact: Fact,
    pub(crate) attribution: bool,
    pub(crate) conflict: bool,
}

impl StoredFact {
    pub(super) fn read(row: &Row<'_>) -> rusqlite::Result<Self> {
        let counts = Counters {
            input: row.get(4)?,
            reads: row.get(5)?,
            writes: row.get(6)?,
            output: row.get(7)?,
            reasoning: row.get(8)?,
            total: row.get(9)?,
        };
        let fact = Fact {
            response: row.get(0)?,
            at_ms: row.get(1)?,
            model: row.get(3)?,
            counts,
        };
        if !counts.valid() || fact.at_ms < 0 {
            return Err(Error::InvalidQuery);
        }

        Ok(Self {
            fact,
            attribution: row.get(2)?,
            conflict: row.get(10)?,
        })
    }
}

pub(crate) enum Cursor {
    Facts {
        floor: Option<i64>,
        time: i64,
        response: Digest,
    },
    Alternates {
        floor: i64,
        row: i64,
    },
    Gaps(i64),
    Days(Digest, u64, i64),
}

impl Cursor {
    pub(crate) fn from_ms(first: i64) -> Self {
        Self::start(first, Some(first))
    }

    /// The caller already queried gaps and retained the earliest deadline for each reason.
    pub(crate) fn new_facts(first: i64) -> Self {
        Self::start(first, None)
    }

    fn start(first: i64, floor: Option<i64>) -> Self {
        // The keyset predicate is strictly greater than the prior time and response pair.
        Self::Facts {
            floor,
            time: first.saturating_sub(1),
            response: [u8::MAX; 32],
        }
    }
}

pub(crate) struct Page {
    pub(crate) next: Option<Cursor>,
    pub(crate) facts: Vec<StoredFact>,
    pub(crate) gaps: Vec<(Gap, Option<i64>)>,
}

impl Index {
    pub(crate) fn next_at(&mut self, cutoff_ms: i64) -> Result<Option<i64>, HistoryError> {
        let tx = self.db.transaction()?;
        validate_meta(&tx, &self.scope)?;
        let first = tx.query_row(
            "SELECT min(at_ms) FROM fact WHERE at_ms>=?1",
            [cutoff_ms],
            |r| r.get(0),
        )?;
        tx.commit()?;

        Ok(first)
    }

    pub(crate) fn page(&mut self, cursor: Cursor, cutoff_ms: i64) -> Result<Page, HistoryError> {
        let tx = self.db.transaction()?;
        validate_meta(&tx, &self.scope)?;
        let page = match cursor {
            Cursor::Facts {
                floor,
                time,
                response,
            } => Self::facts(&tx, floor, time, response, cutoff_ms)?,
            Cursor::Alternates { floor, row } => Self::alternates(&tx, floor, row, cutoff_ms)?,
            Cursor::Gaps(row) => Self::gaps(&tx, row)?,
            Cursor::Days(source, generation, day) => Self::days(&tx, source, generation, day)?,
        };
        tx.commit()?;

        Ok(page)
    }

    fn facts(
        db: &Connection,
        floor: Option<i64>,
        time: i64,
        response: Digest,
        cutoff: i64,
    ) -> Result<Page, HistoryError> {
        let mut statement = db.prepare_cached(
            "SELECT response,at_ms,attribution,model,input,reads,writes,output,
                    reasoning,total,conflict
             FROM fact WHERE (at_ms,response) > (?1,?2) AND at_ms < ?3
             ORDER BY at_ms,response LIMIT ?4",
        )?;
        let rows = statement.query_map(params![time, response, cutoff, PAGE], StoredFact::read)?;
        let facts: Vec<StoredFact> = rows.collect::<Result<_, _>>()?;

        let next = match facts.last() {
            Some(row) if facts.len() == PAGE => Some(Cursor::Facts {
                floor,
                time: row.fact.at_ms,
                response: row.fact.response,
            }),
            _ => floor.map(|floor| Cursor::Alternates { floor, row: 0 }),
        };

        Ok(Page {
            next,
            facts,
            gaps: Vec::new(),
        })
    }

    fn alternates(
        db: &Connection,
        floor: i64,
        row: i64,
        cutoff: i64,
    ) -> Result<Page, HistoryError> {
        let mut statement = db.prepare_cached(
            "SELECT a.rowid,a.at_ms,f.conflict,f.at_ms FROM alternate_time AS a
             JOIN fact AS f ON f.response=a.response
             WHERE a.rowid > ?1 ORDER BY a.rowid LIMIT ?2",
        )?;
        let mut rows = statement.query(params![row, PAGE])?;
        let mut gaps = Vec::new();
        let mut next = Cursor::Gaps(0);
        let mut obsolete = Vec::new();

        for index in 1..=PAGE {
            let Some(entry) = rows.next()? else {
                break;
            };
            if index == PAGE {
                next = Cursor::Alternates {
                    floor,
                    row: entry.get(0)?,
                };
            }

            // Do not publish gaps for expired parent facts while pruning is still pending.
            let first: i64 = entry.get(3)?;
            let at = entry.get(1)?;
            if at < first {
                // A reimport replaced an expired observation without cascading
                // through every old copy in the same commit.
                obsolete.push(entry.get::<_, i64>(0)?);
                continue;
            }
            if !(floor..cutoff).contains(&first) {
                continue;
            }

            let reason = if entry.get::<_, bool>(2)? {
                Gap::Conflict
            } else {
                Gap::Attribution
            };
            gaps.push((reason, Some(at)));
        }

        drop(rows);
        remove_rows(db, "DELETE FROM alternate_time WHERE rowid=?1", obsolete)?;

        Ok(Page {
            next: Some(next),
            facts: Vec::new(),
            gaps,
        })
    }

    fn gaps(db: &Connection, row: i64) -> Result<Page, HistoryError> {
        // An interrupted archive replay can finish in a later generation.
        // Retire older read errors in pages, preserving an incomplete last line.
        let mut statement = db.prepare_cached(
            "SELECT g.rowid,g.reason,g.at_ms,
              (s.state='complete' AND g.generation<s.generation)
              OR (s.archive=1 AND s.state='pending' AND g.generation<s.generation
                  AND g.reason='unreadable' AND g.at_ms=-1 AND g.related=x'')
              OR (length(g.related)>0 AND EXISTS(SELECT 1 FROM fact WHERE response=g.related))
              OR (g.reason='legacy' AND g.at_ms>=0 AND EXISTS(
                  SELECT 1 FROM source_day WHERE source_key=g.source_key
                  AND generation=g.generation AND day_ms=g.at_ms-g.at_ms%?3))
             FROM gap g JOIN source s ON s.key=g.source_key
             WHERE g.rowid > ?1 ORDER BY g.rowid LIMIT ?2",
        )?;
        let mut rows = statement.query(params![row, PAGE, DAY_MS])?;
        let mut gaps = Vec::new();
        let mut obsolete = Vec::new();
        let mut next = Some(Cursor::Days([0; 32], 0, 0));

        for index in 1..=PAGE {
            let Some(entry) = rows.next()? else {
                break;
            };
            if index == PAGE {
                next = Some(Cursor::Gaps(entry.get(0)?));
            }
            if entry.get::<_, bool>(3)? {
                obsolete.push(entry.get::<_, i64>(0)?);
                continue;
            }

            let reason = match entry.get::<_, String>(1)?.as_str() {
                "invalid" => Gap::InvalidRecord,
                "oversize" => Gap::Oversize,
                "legacy" => Gap::Legacy,
                "unmatched" => Gap::Unmatched,
                "archive" => Gap::Archive,
                "unreadable" => Gap::Unreadable,
                _ => return Err(HistoryError::RebuildRequired),
            };
            let at: i64 = entry.get(2)?;
            gaps.push((reason, (at != -1).then_some(at)));
        }

        drop(rows);
        remove_rows(db, "DELETE FROM gap WHERE rowid=?1", obsolete)?;
        Ok(Page {
            next,
            facts: Vec::new(),
            gaps,
        })
    }

    fn days(
        db: &Connection,
        source: Digest,
        generation: u64,
        day: i64,
    ) -> Result<Page, HistoryError> {
        let mut statement = db.prepare_cached(
            "SELECT d.source_key,d.generation,d.day_ms,
                    s.state='complete' AND d.generation<s.generation
             FROM source_day d JOIN source s ON s.key=d.source_key
             WHERE (d.source_key,d.generation,d.day_ms)>(?1,?2,?3)
             ORDER BY d.source_key,d.generation,d.day_ms LIMIT ?4",
        )?;
        let mut rows = statement.query(params![source, generation, day, PAGE])?;
        let mut obsolete = Vec::new();
        let mut next = None;

        for index in 1..=PAGE {
            let Some(entry) = rows.next()? else {
                break;
            };
            let key = (entry.get(0)?, entry.get(1)?, entry.get(2)?);
            if index == PAGE {
                next = Some(Cursor::Days(key.0, key.1, key.2));
            }
            if entry.get::<_, bool>(3)? {
                obsolete.push(key);
            }
        }

        drop(rows);
        if !obsolete.is_empty() {
            let mut remove = db.prepare_cached(
                "DELETE FROM source_day WHERE source_key=?1 AND generation=?2 AND day_ms=?3",
            )?;
            for key in obsolete {
                remove.execute(key)?;
            }
        }

        let mut gaps = Vec::new();
        if next.is_none() {
            let pending: bool = db.query_row(
                "SELECT EXISTS(SELECT 1 FROM source WHERE state='pending')",
                [],
                |row| row.get(0),
            )?;
            if pending {
                gaps.push((Gap::PendingLine, None));
            }

            let unfinished: bool = db.query_row(
                "SELECT EXISTS(SELECT 1 FROM source WHERE state='reading')",
                [],
                |row| row.get(0),
            )?;
            if unfinished {
                gaps.push((Gap::Unreadable, None));
            }
        }

        Ok(Page {
            next,
            facts: Vec::new(),
            gaps,
        })
    }
}

fn remove_rows(db: &Connection, sql: &str, obsolete: Vec<i64>) -> Result<(), HistoryError> {
    if !obsolete.is_empty() {
        let mut remove = db.prepare_cached(sql)?;
        for id in obsolete {
            remove.execute([id])?;
        }
    }

    Ok(())
}
