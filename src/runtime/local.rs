//! Single-owner, cooperative local worker state. Drop it before deleting the index or its key.

mod cleanup;
mod work;

use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use jiff::Timestamp;
use jiff::tz::TimeZone;

use self::work::{Queue, Task, Work, WriteBudget};
use crate::domain::period::Calendar;
use crate::domain::pricing::Catalog;
use crate::domain::usage::{Digest, Gap, RETENTION_MS, ScanState, Stamp, Summaries, UsageSnapshot};
use crate::platform::history::Home;
use crate::storage::index::{Cursor, Index, Update};
use crate::usage::discover::owner;
use crate::usage::reader::Reader;
use crate::usage::{Keys, catalog};

pub(crate) use crate::domain::usage::HistoryError;
pub(crate) use cleanup::{Quarantine, clear_index, database_for_open, inspect_index};

const CLOCK_JUMP_MS: i64 = 48 * 60 * 60 * 1000;
const CLOCK_RECHECK: Duration = Duration::from_secs(5);

/// Continue indexing against the last trusted retention horizon while the clock is uncertain.
struct ClockHold {
    trusted_ms: i64,
    candidate_ms: i64,
    since: Instant,
}

impl ClockHold {
    fn new(trusted_ms: i64, candidate_ms: i64) -> Self {
        Self {
            trusted_ms,
            candidate_ms,
            since: Instant::now(),
        }
    }

    fn delay(&self) -> Duration {
        CLOCK_RECHECK.saturating_sub(self.since.elapsed())
    }

    /// Return the outstanding hold, or None once both clocks confirm the advance.
    /// Consistent notifications must neither release the hold early nor restart it.
    fn observe(previous: Option<Self>, trusted_ms: i64, wall_ms: i64) -> Option<Self> {
        if let Some(hold) = previous {
            let elapsed = hold.since.elapsed();
            let expected = hold.candidate_ms.saturating_add(elapsed.as_millis() as i64);
            // A stationary wall clock cannot confirm a full recheck interval.
            if wall_ms.abs_diff(expected) < CLOCK_RECHECK.as_millis() as u64 {
                return (elapsed < CLOCK_RECHECK).then_some(hold);
            }
        }

        Some(Self::new(trusted_ms, wall_ms))
    }
}

pub(crate) struct History {
    home: Home,
    keys: Keys,
    prices: Catalog,
    index: Index,
    calendar: Calendar,
    summaries: Summaries,
    query: Option<Cursor>,
    future_ms: Option<i64>,
    future_gaps: Vec<(Gap, i64)>,
    queue: Queue,
    import_budget: WriteBudget,
    prune_budget: WriteBudget,
    refresh_gaps: bool,
    corrected: bool,
    prune: bool,
    clock_check: Option<ClockHold>,
}

impl History {
    /// Call only after consent for this root has been saved. Arm directory watches first.
    pub(crate) fn open(
        home: &Path,
        database: &Path,
        key: Digest,
        now: Timestamp,
        zone: TimeZone,
    ) -> Result<Self, HistoryError> {
        let home = Home::bind(home).map_err(|_| HistoryError::ScopeChanged)?;
        let path: Vec<u8> = home
            .path()
            .as_os_str()
            .encode_wide()
            .flat_map(u16::to_le_bytes)
            .collect();
        let keys = Keys::new(key, &home.id, &path);
        let index = Index::open(database, keys.scope_id())?;
        let prices = catalog::load(&keys).ok_or(HistoryError::Unavailable)?;
        let calendar = Calendar::new(now, zone);
        let cutoff = calendar.cutoff_ms;
        let clock_check = index
            .last_observed
            .filter(|last| cutoff.saturating_sub(*last) > CLOCK_JUMP_MS)
            .map(|last| ClockHold::new(last, cutoff));
        let mut queue = Queue::default();
        queue.reconcile(&home, calendar.end);

        Ok(Self {
            home,
            keys,
            prices,
            index,
            calendar,
            summaries: Summaries::default(),
            query: Some(Cursor::from_ms(cutoff - RETENTION_MS)),
            future_ms: None,
            future_gaps: Vec::new(),
            queue,
            import_budget: WriteBudget::new(),
            prune_budget: WriteBudget::new(),
            refresh_gaps: false,
            corrected: false,
            prune: false,
            clock_check,
        })
    }

    /// Request a bounded inventory after watcher overflow, resume or manual refresh.
    pub(crate) fn reconcile(&mut self) {
        self.queue.reconcile(&self.home, self.calendar.end);
    }

    /// Queue a coalesced absolute path, read only on the next step.
    pub(crate) fn changed(&mut self, path: &Path) {
        self.queue.changed(&self.home, path, self.calendar.end);
    }

    /// Invalidate every period together. A fresh clock observation can release a pruning hold.
    pub(crate) fn set_calendar(
        &mut self,
        now: Timestamp,
        zone: TimeZone,
    ) -> Result<(), HistoryError> {
        self.validate_home()?;
        let current = Calendar::new(now, zone);
        let trusted = self.retention_time();
        if current.cutoff_ms.saturating_sub(trusted) > CLOCK_JUMP_MS {
            self.clock_check =
                ClockHold::observe(self.clock_check.take(), trusted, current.cutoff_ms);
            self.prune = false;
        } else {
            self.clock_check = None;
        }

        self.calendar = current;
        self.query_all();
        self.reconcile();

        Ok(())
    }

    pub(crate) fn busy(&self) -> bool {
        self.query.is_some()
            || self.queue.busy()
            || self.corrected
            || self.refresh_gaps
            || self.prune
    }

    /// A record becomes eligible one millisecond after its own timestamp.
    /// After a large clock jump, also wake once to recheck the retention horizon.
    pub(crate) fn delay(&self, now: Timestamp) -> Option<Duration> {
        if self.busy() {
            return Some(Duration::ZERO);
        }

        let next = self
            .future_ms
            .into_iter()
            .chain(self.future_gaps.iter().map(|(_, at)| *at))
            .min();
        let future = next.map(|at| {
            let next = at.saturating_add(1);
            let wait_ms = next.saturating_sub(now.as_millisecond()).max(0);
            Duration::from_millis(wait_ms as u64)
        });

        future
            .into_iter()
            .chain(self.clock_check.as_ref().map(ClockHold::delay))
            .min()
    }

    pub(crate) fn snapshot(&self) -> [UsageSnapshot; 3] {
        let pending = self.busy() || self.clock_check.is_some();
        if self.queue.gaps.is_empty() {
            return self
                .summaries
                .snapshot(&self.calendar, &self.prices, pending);
        }

        let mut summaries = self.summaries.clone();
        for gap in &self.queue.gaps {
            summaries.gap(&self.calendar, *gap, None);
        }

        summaries.snapshot(&self.calendar, &self.prices, pending)
    }

    /// Service controls between calls. Stop stepping while locked, suspended or disabled.
    pub(crate) fn step(
        &mut self,
        now: Timestamp,
        cancelled: impl Fn() -> bool,
    ) -> Result<(), HistoryError> {
        if cancelled() {
            return Ok(());
        }

        let cutoff = now.as_millisecond();
        let recheck = self
            .clock_check
            .as_ref()
            .is_some_and(|hold| hold.delay().is_zero());
        if recheck
            || cutoff < self.calendar.cutoff_ms
            || self.calendar.zone.to_datetime(now).date() != self.calendar.end
        {
            self.set_calendar(now, self.calendar.zone.clone())?;
        } else if self.query.is_none() {
            let previous = self.calendar.cutoff_ms;
            self.calendar.cutoff_ms = cutoff;
            self.future_gaps.retain(|(reason, at)| {
                if *at >= cutoff {
                    return true;
                }

                self.summaries.gap(&self.calendar, *reason, Some(*at));
                false
            });

            if self.future_ms.is_some_and(|at| at < cutoff) {
                if self.corrected {
                    self.query_all();
                } else {
                    // Earlier facts are unchanged and already included in all three periods.
                    self.future_ms = None;
                    self.query = Some(Cursor::new_facts(previous));
                }
            }
        }

        // A steady stream of small appends must not postpone correction until an idle turn.
        if self.corrected && self.queue.live_hint_ready() {
            self.query_all();
        }

        if let Some(cursor) = self.query.take() {
            self.validate_home()?;
            return self.read_page(cursor);
        }

        match self.queue.next(self.prune) {
            Work::Discover => {
                self.validate_home()?;
                self.queue.discovering(&self.home, &cancelled);
            }
            Work::Start(path, live) => self.begin(path, live)?,
            Work::Read(task, live) => self.read(task, live, &cancelled)?,
            Work::Finish => {
                self.validate_home()?;
                if self.clock_check.is_none() {
                    if self.queue.gaps.is_empty() {
                        self.index.reconciled(cutoff)?;
                    }
                    self.prune = true;
                }
                self.queue.finished(&self.home, self.calendar.end);
            }
            Work::Settle => self.settle()?,
        }

        Ok(())
    }

    fn validate_home(&self) -> Result<(), HistoryError> {
        self.home.check().map_err(|_| HistoryError::ScopeChanged)
    }

    fn retention_time(&self) -> i64 {
        let cutoff = self.calendar.cutoff_ms;
        self.clock_check
            .as_ref()
            .map_or(cutoff, |hold| cutoff.min(hold.trusted_ms))
    }

    fn note_future(&mut self, at_ms: i64) {
        if at_ms >= self.calendar.cutoff_ms {
            self.future_ms = Some(self.future_ms.map_or(at_ms, |at| at.min(at_ms)));
        }
    }

    fn note_gap(&mut self, reason: Gap, at: Option<i64>) {
        let Some(at) = at.filter(|&at| at >= self.calendar.cutoff_ms) else {
            self.summaries.gap(&self.calendar, reason, at);
            return;
        };

        // One deadline per reason suffices. A new local day or time zone requeries
        // every period before any later occurrence can affect a different date.
        if let Some((_, earliest)) = self.future_gaps.iter_mut().find(|(gap, _)| *gap == reason) {
            *earliest = at.min(*earliest);
        } else {
            self.future_gaps.push((reason, at));
        }
    }

    fn query_all(&mut self) {
        self.summaries = Summaries::default();
        self.query = Some(Cursor::from_ms(self.calendar.cutoff_ms - RETENTION_MS));
        self.future_ms = None;
        self.future_gaps.clear();
        self.corrected = false;
        self.refresh_gaps = false;
    }

    fn read_page(&mut self, cursor: Cursor) -> Result<(), HistoryError> {
        let page = self.index.page(cursor, self.calendar.cutoff_ms)?;
        for row in page.facts {
            let first = row.fact.at_ms;
            if !row.conflict {
                self.summaries
                    .include(&self.calendar, &self.prices, &row.fact);
            }
            if row.conflict || row.attribution {
                let reason = if row.conflict {
                    Gap::Conflict
                } else {
                    Gap::Attribution
                };
                self.summaries.gap(&self.calendar, reason, Some(first));
            }
        }

        for (gap, at) in page.gaps {
            self.note_gap(gap, at);
        }

        self.query = page.next;
        if self.query.is_none()
            && let Some(next) = self.index.next_at(self.calendar.cutoff_ms)?
        {
            self.note_future(next);
        }

        Ok(())
    }

    fn begin(&mut self, path: PathBuf, live: bool) -> Result<(), HistoryError> {
        self.validate_home()?;
        let Some(thread) = owner(&path) else {
            return Ok(());
        };

        let compressed = path.extension().is_some_and(|ext| ext == "zst");
        if compressed {
            match self.home.source(&path.with_extension("")) {
                Ok(_) => return Ok(()),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(_) => {
                    self.queue.flag(Gap::Unreadable);
                    return Ok(());
                }
            }
        }

        let (file, id) = match self.home.source(&path) {
            Ok(source) => source,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                if live {
                    self.reconcile();
                }
                return Ok(());
            }
            Err(_) => {
                self.queue.flag(Gap::Unreadable);
                return Ok(());
            }
        };

        let key = self.keys.source(&id);
        if self.queue.active(key, &path, live) {
            return Ok(());
        }
        let Ok(metadata) = file.metadata() else {
            self.queue.flag(Gap::Unreadable);
            return Ok(());
        };
        let stamp = Stamp {
            compressed,
            length: metadata.len(),
            modified: metadata.last_write_time(),
        };
        let previous = self.index.checkpoint(key, self.retention_time())?;

        match Reader::begin(file, thread, stamp, previous, &self.keys) {
            Ok(Some(reader)) => {
                self.queue.resume(
                    Box::new(Task {
                        path,
                        key,
                        previous,
                        reader,
                    }),
                    live,
                );
            }
            Ok(None) => {}
            Err(_) => self.queue.flag(Gap::Unreadable),
        }

        Ok(())
    }

    fn read(
        &mut self,
        mut task: Box<Task>,
        live: bool,
        cancelled: &impl Fn() -> bool,
    ) -> Result<(), HistoryError> {
        let start = Instant::now();
        self.validate_home()?;
        let limit = self.import_budget.rows(live || self.queue.live_waiting());
        let (next, batch) = match task.reader.slice(&self.keys, limit, cancelled) {
            Ok(Some(slice)) => slice,
            Ok(None) => {
                self.reconcile();
                return Ok(());
            }
            Err(_) => {
                self.queue.flag(Gap::Unreadable);
                return Ok(());
            }
        };

        // An archive retry can reach exactly the old offset in its first slice.
        let committed = task
            .previous
            .filter(|p| p.generation == next.generation && p.state != ScanState::Unreadable)
            .map_or(0, |p| p.offset);
        if next.state == ScanState::Reading && committed == next.offset {
            // A slice may end in the middle of an oversized line.
            self.queue.resume(task, live);
            return Ok(());
        }

        if cancelled() {
            self.reconcile();
            return Ok(());
        }

        let update = Update {
            source: task.key,
            previous: task.previous,
            next,
            batch: &batch,
            now_ms: self.retention_time(),
        };
        let Some(delta) = self.index.commit(update, cancelled)? else {
            self.reconcile();
            return Ok(());
        };

        // Short live appends and sparse slices cannot predict the cost of a full batch.
        if batch.facts.len() == limit {
            self.import_budget
                .completed(limit, start.elapsed(), delta.commit_time);
        }

        self.refresh_gaps |= delta.gaps_changed;
        if delta.corrected {
            // Retire invalidated observations immediately, then requery once after replay.
            self.corrected = true;
            self.summaries = Summaries::default();
        }
        if !self.corrected {
            for fact in delta.added {
                if fact.at_ms >= self.calendar.cutoff_ms {
                    self.note_future(fact.at_ms);
                } else {
                    self.summaries.include(&self.calendar, &self.prices, &fact);
                }
            }
        }

        if next.state == ScanState::Reading {
            task.previous = Some(next);
            self.queue.after_commit(task, live);
        }

        Ok(())
    }

    fn settle(&mut self) -> Result<(), HistoryError> {
        if self.prune {
            let complete = self.queue.can_expire_sources();
            let limit = self.prune_budget.rows(self.queue.live_waiting());
            let start = Instant::now();
            let page = self
                .index
                .prune(self.calendar.cutoff_ms - RETENTION_MS, complete, limit)?;
            if page.full_fact_page {
                self.prune_budget
                    .completed(limit, start.elapsed(), page.commit_time);
            }
            self.prune = page.more;
            self.corrected |= page.promoted;
            self.refresh_gaps = true;
        } else if self.corrected {
            self.query_all();
        } else if self.refresh_gaps {
            self.summaries.clear_source_gaps();
            self.future_gaps
                .retain(|(gap, _)| matches!(gap, Gap::Attribution | Gap::Conflict));
            self.query = Some(Cursor::Gaps(0));
            self.refresh_gaps = false;
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests;
