//! Bound discovered paths and keep fresh appends ahead of backfill without starving the latter.

use std::collections::{BinaryHeap, VecDeque};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use jiff::civil::Date;

use crate::domain::usage::{Checkpoint, Digest, Gap};
use crate::platform::history::Home;
use crate::usage::discover::{Inventory, Visit, owner};
use crate::usage::reader::{MAX_RECORDS, Reader, SLICE};

const MAX_HINTS: usize = 128;

/// Keep a short batch ready even after a long stretch of quiet backfill.
pub(super) struct WriteBudget {
    live: usize,
    quiet: usize,
}

impl WriteBudget {
    pub(super) fn new() -> Self {
        Self {
            live: MAX_RECORDS,
            quiet: MAX_RECORDS,
        }
    }

    pub(super) fn rows(&self, live_waiting: bool) -> usize {
        // Limit quiet work to two transactions per 256 rows unless the
        // reader hits another bound. Allow shorter batches for live files.
        if live_waiting {
            self.live.max(MAX_RECORDS / 4)
        } else {
            self.quiet.max(MAX_RECORDS / 2)
        }
    }

    pub(super) fn completed(&mut self, rows: usize, elapsed: Duration, commit: Duration) {
        let next = |previous: usize, cost: Duration| {
            let estimate = rows as u128 * SLICE.as_micros() / cost.as_micros().max(1);
            let target = estimate.min(MAX_RECORDS as u128) as usize;
            (previous + target).div_ceil(2)
        };

        // Approximate the fixed journal and flush cost as half a commit.
        // Reserve it for the next live write. Splitting quiet work repeats
        // that cost, but a slow commit alone must still shrink the batch.
        let flush = commit / 2;
        let live_cost = elapsed.saturating_add(flush);
        let quiet_cost = elapsed.saturating_sub(flush).max(commit);
        self.live = next(self.rows(true), live_cost);
        self.quiet = next(self.rows(false), quiet_cost);
    }
}

pub(super) struct Task {
    pub(super) path: PathBuf,
    pub(super) key: Digest,
    pub(super) previous: Option<Checkpoint>,
    pub(super) reader: Reader,
}

pub(super) enum Work {
    Discover,
    Start(PathBuf, bool),
    Read(Box<Task>, bool),
    Finish,
    Settle,
}

#[derive(Default)]
pub(super) struct Queue {
    inventory: Option<Inventory>,
    candidates: BinaryHeap<(bool, u64, PathBuf)>,
    hints: VecDeque<PathBuf>,
    live: Option<Box<Task>>,
    older: Option<Box<Task>>,
    after_older: Option<PathBuf>,
    live_slices: u8,
    since_prune: u8,
    finishing: bool,
    repeat: bool,
    pub(super) gaps: Vec<Gap>,
}

impl Queue {
    pub(super) fn reconcile(&mut self, home: &Home, date: Date) {
        if self.finishing {
            self.repeat = true;
        } else {
            self.inventory = Some(Inventory::new(home.path(), date));
            self.finishing = true;
            self.gaps.clear();
        }
    }

    pub(super) fn changed(&mut self, home: &Home, path: &Path, date: Date) {
        let Ok(relative) = home.relative(path) else {
            return;
        };

        if owner(relative).is_none() {
            if path.extension().is_none() {
                self.reconcile(home, date);
            }
            return;
        }

        // Reserve one slot for a plain reader yielding after a committed slice.
        let pending = self.hints.len() + usize::from(self.live.is_some());
        if pending >= MAX_HINTS || path.extension().is_some_and(|s| s == "zst") {
            self.reconcile(home, date);
        } else if !self.hints.iter().any(|p| p == path) {
            self.hints.push_back(path.to_owned());
        }
    }

    pub(super) fn flag(&mut self, gap: Gap) {
        if !self.gaps.contains(&gap) {
            self.gaps.push(gap);
        }
    }

    pub(super) fn busy(&self) -> bool {
        self.finishing
            || !self.hints.is_empty()
            || self.live.is_some()
            || self.older.is_some()
            || self.after_older.is_some()
    }

    pub(super) fn live_hint_ready(&self) -> bool {
        self.live.is_none()
            && (!self.hints.is_empty() || (self.older.is_none() && self.after_older.is_some()))
    }

    pub(super) fn live_waiting(&self) -> bool {
        // A follow-up for this same fixed-end scan cannot run until it finishes.
        self.live.is_some() || !self.hints.is_empty()
    }

    pub(super) fn can_expire_sources(&self) -> bool {
        !self.finishing && !self.gaps.contains(&Gap::Unreadable)
    }

    pub(super) fn next(&mut self, prune: bool) -> Work {
        // A stream of notifications has no end. Finish the bounded inventory
        // once its own candidates are read and keep processing queued appends.
        let drained =
            self.older.is_none() && self.candidates.is_empty() && self.inventory.is_none();
        if self.finishing && drained && self.live.is_none() {
            return Work::Finish;
        }

        // Expire at most one page per three busy slices. An overlapping
        // inventory postpones removal of missing-source checkpoints.
        if prune && self.since_prune >= 3 {
            self.since_prune = 0;
            return Work::Settle;
        }
        self.since_prune = if prune { self.since_prune + 1 } else { 0 };

        if self.live_slices < 3 || drained {
            if let Some(task) = self.live.take() {
                self.live_slices = self.live_slices.saturating_add(1);
                return Work::Read(task, true);
            }
            let follow_up = if self.older.is_none() {
                self.after_older.take()
            } else {
                None
            };
            if let Some(path) = follow_up.or_else(|| self.hints.pop_front()) {
                self.live_slices = self.live_slices.saturating_add(1);
                return Work::Start(path, true);
            }
        }

        self.live_slices = 0;
        if let Some(task) = self.older.take() {
            Work::Read(task, false)
        } else if let Some((_, _, path)) = self.candidates.pop() {
            Work::Start(path, false)
        } else if self.inventory.is_some() {
            Work::Discover
        } else {
            self.since_prune = 0;
            Work::Settle
        }
    }

    pub(super) fn discovering(&mut self, home: &Home, cancelled: &impl Fn() -> bool) {
        let start = Instant::now();
        for _ in 0..MAX_RECORDS {
            if cancelled() || start.elapsed() >= SLICE {
                break;
            }
            let Some(inventory) = &mut self.inventory else {
                break;
            };

            match inventory.step(|path| home.entries(path)) {
                Visit::Candidate(path, modified) => {
                    let plain = path.extension().is_some_and(|ext| ext == "jsonl");
                    self.candidates.push((plain, modified, path));
                }
                Visit::Continue => {}
                Visit::Gap(gap) => self.flag(gap),
                Visit::Done => self.inventory = None,
            }
        }
    }

    /// The same file can appear under a new name. Never advance two cursors for one source.
    pub(super) fn active(&mut self, key: Digest, path: &Path, live: bool) -> bool {
        if self.older.as_ref().is_some_and(|task| task.key == key) {
            if live {
                // Defer this append until its fixed end. Promoting the whole scan
                // would block fresh data from every other file behind backfill.
                self.after_older = Some(path.to_owned());
            }
            return true;
        }

        self.live.as_ref().is_some_and(|task| task.key == key)
    }

    pub(super) fn resume(&mut self, task: Box<Task>, live: bool) {
        // A newly arrived long file can itself become the backfill.
        if live && (self.older.is_some() || self.after_older.is_some()) {
            self.live = Some(task);
        } else {
            self.older = Some(task);
        }
    }

    pub(super) fn after_commit(&mut self, task: Box<Task>, live: bool) {
        // Only plain files enter the priority slot. Resume from a verified checkpoint
        // after other writers have had a turn. Never drop a fragment without progress.
        if live && self.hints.iter().any(|path| *path != task.path) {
            if !self.hints.contains(&task.path) {
                self.hints.push_back(task.path);
            }
        } else {
            self.resume(task, live);
        }
    }

    pub(super) fn finished(&mut self, home: &Home, date: Date) {
        self.finishing = false;
        if std::mem::take(&mut self.repeat) {
            self.reconcile(home, date);
        }
    }
}
