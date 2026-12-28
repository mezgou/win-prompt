//! The local worker owns the watch, file reader and SQLite connection together.
//! The control slot is independent of queued writes. A revoked scan sees its
//! token as soon as the UI changes the desired permission.

use std::collections::BTreeSet;
use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use jiff::Timestamp;

use super::{Operation, Outcome, Preferences, Receiver, Reply, Sender, load, save, sources};
use crate::app::Event;
use crate::app::history::{Observation, Plan, Ticket};
use crate::domain::usage::{Digest, HistoryError};
use crate::platform::local::Directory;
use crate::platform::watch::{Changes, Watch};
use crate::runtime::local::{History, Quarantine, clear_index, inspect_index};

const QUIET: Duration = Duration::from_millis(250);
const MAX_DELAY: Duration = Duration::from_secs(2);
const MAX_PATHS: usize = 128;

struct Follow {
    plan: Plan,
    cancel: Arc<AtomicBool>,
}

enum Directive {
    Follow(Follow),
    Stop,
}

#[derive(Default)]
pub(super) struct Shared {
    desired: Mutex<Option<Directive>>,
    progress: Mutex<Option<Observation>>,
    closed: AtomicBool,
}

#[derive(Default)]
pub(super) struct Control {
    pub(super) shared: Arc<Shared>,
    current: Option<(Ticket, u64, Arc<AtomicBool>)>,
}

impl Control {
    pub(super) fn set(&mut self, commands: &Sender<Operation>, plan: Option<Plan>) {
        let next = plan.as_ref().map(|plan| (plan.ticket, plan.refresh));
        if self
            .current
            .as_ref()
            .map(|(ticket, retry, _)| (*ticket, *retry))
            == next
        {
            return;
        }

        let previous = self.current.take();
        if let Some((ticket, _, flag)) = &previous
            && next.is_none_or(|(new, _)| ticket.generation != new.generation)
        {
            flag.store(true, Ordering::Release);
        }
        let request = if let Some(plan) = plan {
            let flag = previous
                .filter(|(ticket, _, _)| ticket.generation == plan.ticket.generation)
                .map(|(_, _, flag)| flag)
                .unwrap_or_default();
            self.current = Some((plan.ticket, plan.refresh, Arc::clone(&flag)));
            Directive::Follow(Follow { plan, cancel: flag })
        } else {
            Directive::Stop
        };
        let old = self
            .shared
            .desired
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .replace(request);
        drop(old);
        commands.wake();
    }

    pub(super) fn progress(&self) -> Option<Event> {
        let mut slot = self
            .shared
            .progress
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        slot.take().map(Event::UsageObserved)
    }

    pub(super) fn close(&mut self, commands: &Sender<Operation>) {
        if let Some((_, _, flag)) = self.current.take() {
            flag.store(true, Ordering::Release);
        }
        self.shared.closed.store(true, Ordering::Release);
        commands.wake();
    }
}

#[derive(Default)]
struct Batch {
    paths: BTreeSet<PathBuf>,
    scan: bool,
    deadline: Option<(Instant, Instant)>,
}

impl Batch {
    fn hint(&mut self, changes: Changes, now: Instant) {
        match changes {
            Changes::Paths(paths) if paths.is_empty() => return,
            Changes::Paths(paths) if !self.scan => {
                self.paths.extend(paths);
                if self.paths.len() > MAX_PATHS {
                    self.scan = true;
                }
            }
            _ => self.scan = true,
        }
        if self.scan {
            self.paths.clear();
        }
        let limit = self.deadline.map_or(now + MAX_DELAY, |(_, limit)| limit);
        self.deadline = Some(((now + QUIET).min(limit), limit));
    }

    fn delay(&self, now: Instant) -> Option<Duration> {
        self.deadline
            .map(|(at, _)| at.saturating_duration_since(now))
    }

    fn apply(&mut self, history: &mut History) {
        if self.scan {
            history.reconcile();
        } else {
            for path in &self.paths {
                history.changed(path);
            }
        }
        *self = Self::default();
    }
}

struct Scan {
    follow: Follow,
    history: History,
    home: PathBuf,
    watch: Option<Watch>,
    changes: Batch,
    publish_at: Instant,
    sequence: u64,
}

fn index_error(error: io::Error) -> HistoryError {
    match error.kind() {
        io::ErrorKind::StorageFull => HistoryError::DiskFull,
        io::ErrorKind::InvalidData => HistoryError::RebuildRequired,
        _ => HistoryError::Unavailable,
    }
}

impl Scan {
    fn start(
        follow: Follow,
        location: &impl Fn() -> io::Result<PathBuf>,
        data: &Directory,
    ) -> Result<Self, HistoryError> {
        let root = sources::Root::approved(location, follow.plan.scope)?;
        let home = root.path;
        let watch = Watch::start(&home).ok();
        let database = data.database().map_err(index_error)?;
        let key = data.index_key().map_err(index_error)?;
        let history = History::open(
            &home,
            &database,
            key,
            Timestamp::now(),
            follow.plan.zone.clone(),
        )
        .inspect_err(|error| {
            if *error == HistoryError::RebuildRequired {
                let _ = data.quarantine_index();
            }
        })?;
        Ok(Self {
            follow,
            history,
            home,
            watch,
            changes: Batch::default(),
            publish_at: Instant::now(),
            sequence: 0,
        })
    }

    /// Reuse the connection on a calendar change or manual refresh.
    fn update(
        &mut self,
        follow: Follow,
        location: &impl Fn() -> io::Result<PathBuf>,
    ) -> Result<(), HistoryError> {
        let _root = sources::Root::approved(location, follow.plan.scope)?;
        if self.watch.is_none() {
            self.watch = Watch::start(&self.home).ok();
        }
        if self.follow.plan.ticket != follow.plan.ticket {
            self.history
                .set_calendar(Timestamp::now(), follow.plan.zone.clone())?;
        } else {
            self.history.reconcile();
        }
        self.follow = follow;
        self.publish_at = Instant::now();
        Ok(())
    }

    fn notified(&mut self) {
        if let Some(watch) = &mut self.watch {
            let changes = watch.drain().unwrap_or_else(|_| {
                self.watch = None;
                Changes::Reconcile
            });
            self.changes.hint(changes, Instant::now());
        }
    }

    fn cancelled(&self) -> bool {
        self.follow.cancel.load(Ordering::Acquire)
    }

    fn delay(&self) -> Option<Duration> {
        self.changes
            .delay(Instant::now())
            .into_iter()
            .chain(self.history.delay(Timestamp::now()))
            .min()
    }

    fn step(&mut self, shared: &Shared, out: &Sender<Reply>) -> Result<(), HistoryError> {
        let now = Instant::now();
        if self.changes.delay(now) == Some(Duration::ZERO) {
            self.changes.apply(&mut self.history);
        }

        let wall = Timestamp::now();
        if self.cancelled() || self.history.delay(wall) != Some(Duration::ZERO) {
            return Ok(());
        }

        let flag = &self.follow.cancel;
        self.history.step(wall, || flag.load(Ordering::Acquire))?;
        let busy = self.history.busy();
        if self.cancelled() || (busy && now < self.publish_at) {
            return Ok(());
        }

        self.sequence = self.sequence.saturating_add(1);
        let observation = Observation {
            ticket: self.follow.plan.ticket,
            sequence: self.sequence,
            watching: self.watch.is_some(),
            summaries: Box::new(self.history.snapshot()),
        };
        self.publish_at = now + QUIET;
        if busy {
            let old = shared
                .progress
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .replace(observation);
            drop(old);
            out.wake();
        } else {
            out.complete(Reply::Usage(observation));
        }
        Ok(())
    }
}

fn rebuild(
    directory: &Directory,
    location: &impl Fn() -> io::Result<PathBuf>,
    previous: Digest,
    next: Digest,
) -> Result<(), HistoryError> {
    let prefs = load(directory).map_err(|_| HistoryError::Unavailable)?;
    if !prefs.history_paused || prefs.history != Some(previous) {
        return Err(HistoryError::ScopeChanged);
    }

    // Keep the reviewed destination and its ancestors stable through deletion.
    let _root = sources::Root::approved(location, next)?;
    clear_index(directory)
}

/// Keep private index maintenance independent of Codex access. Preference
/// acknowledgments always leave the worker before a potentially slow probe.
#[derive(Default)]
struct Maintenance {
    quarantine: Quarantine,
    refresh: bool,
    cleared: Option<Result<bool, HistoryError>>,
    reported: Option<Result<bool, HistoryError>>,
}

impl Maintenance {
    fn preferences(&mut self, prefs: Option<&Preferences>) {
        let Some(prefs) = prefs.filter(|prefs| !prefs.pending_cleanup) else {
            // An unsupported settings file grants no automatic cleanup. A
            // pending removal belongs exclusively to the explicit clear path.
            *self = Self::default();
            return;
        };

        self.cleared = None;
        self.refresh = true;
        if prefs.history.is_some() {
            self.reported = None;
        }
    }

    fn clear(&mut self, directory: &Directory) -> bool {
        let prefs = load(directory);
        self.preferences(prefs.as_ref().ok());
        if !prefs.is_ok_and(|prefs| prefs.pending_cleanup && prefs.history.is_none()) {
            return false;
        }

        let result = clear_index(directory);
        self.cleared = Some(result.map(|()| false));
        result.is_ok()
    }

    fn update(&mut self, directory: &Directory) -> Option<Result<bool, HistoryError>> {
        let status = if let Some(result) = self.cleared.take() {
            result
        } else {
            self.probe(directory)?
        };

        if self.reported == Some(status) {
            return None;
        }
        self.reported = Some(status);

        Some(status)
    }

    fn probe(&mut self, directory: &Directory) -> Option<Result<bool, HistoryError>> {
        let requested = std::mem::take(&mut self.refresh);
        let now = Timestamp::now();
        if !requested && self.quarantine.delay(now) != Some(Duration::ZERO) {
            return None;
        }

        // Recheck the latest persisted decision before expiry, including after
        // a long sleep or an external replacement of the settings file.
        let Ok(prefs) = load(directory) else {
            *self = Self::default();
            return None;
        };
        if prefs.pending_cleanup {
            *self = Self::default();
            return None;
        }

        let change = self.quarantine.check(directory, now);
        if prefs.history.is_some() {
            self.reported = None;
            return None;
        }
        if !requested && change == Ok(false) {
            return None;
        }

        Some(change.and_then(|_| inspect_index(directory)))
    }

    fn delay(&self) -> Option<Duration> {
        self.quarantine.delay(Timestamp::now())
    }
}

pub(super) fn serve(
    directory: Directory,
    inbox: Receiver<Operation>,
    out: &Sender<Reply>,
    shared: &Shared,
    mut registration: impl FnMut(Option<bool>) -> Option<bool>,
    location: impl Fn() -> io::Result<PathBuf>,
) -> io::Result<()> {
    let mut scan: Option<Scan> = None;
    let mut maintenance = Maintenance::default();
    while !shared.closed.load(Ordering::Acquire) {
        let request = shared
            .desired
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        match request {
            Some(Directive::Follow(follow)) if !follow.cancel.load(Ordering::Acquire) => {
                let ticket = follow.plan.ticket;
                let result = if let Some(current) = &mut scan
                    && !current.cancelled()
                    && current.follow.plan.ticket.generation == ticket.generation
                {
                    current.update(follow, &location)
                } else {
                    drop(scan.take());
                    Scan::start(follow, &location, &directory).map(|new| scan = Some(new))
                };
                if let Err(error) = result {
                    scan = None;
                    maintenance.refresh |= error == HistoryError::RebuildRequired;
                    out.complete(Reply::HistoryFailed(ticket, error));
                }
            }
            Some(_) => scan = None,
            None => {}
        }

        while let Ok(operation) = inbox.try_recv() {
            let outcome = match operation {
                Operation::Inspect(_) => Outcome::Location(sources::inspect()),
                Operation::Folder(_) => Outcome::Folder(
                    location()
                        .map_err(|_| HistoryError::ScopeChanged)
                        .and_then(|path| sources::history_folder(&path)),
                ),
                Operation::Read => {
                    let result = load(&directory);
                    maintenance.preferences(result.as_ref().ok());
                    Outcome::Read(result, registration(None))
                }
                Operation::Save(prefs) => {
                    let saved = save(&directory, &prefs);
                    if saved {
                        maintenance.preferences(Some(&prefs));
                    }
                    Outcome::Saved(saved)
                }
                Operation::Startup(enabled) => Outcome::Startup(registration(Some(enabled))),
                Operation::Rebuild { previous, next } => {
                    drop(scan.take());
                    let result = rebuild(&directory, &location, previous, next);
                    if result.is_ok() {
                        maintenance = Maintenance::default();
                    }
                    Outcome::Rebuilt(result)
                }
                Operation::ClearIndex => {
                    drop(scan.take());
                    Outcome::Cleared(maintenance.clear(&directory))
                }
            };
            if !out.complete(Reply::Preferences(outcome)) {
                return Ok(());
            }
        }

        if shared.closed.load(Ordering::Acquire) {
            break;
        }
        if let Some(status) = maintenance.update(&directory)
            && !out.complete(Reply::IndexStatus(status))
        {
            return Ok(());
        }

        if let Some(current) = &mut scan {
            if current.cancelled() {
                scan = None;
                continue;
            }
            if let Err(error) = current.step(shared, out) {
                let ticket = current.follow.plan.ticket;
                scan = None;
                if error == HistoryError::RebuildRequired {
                    let _ = directory.quarantine_index();
                    maintenance.refresh = true;
                }
                out.complete(Reply::HistoryFailed(ticket, error));
                continue;
            }
            let timeout = current.delay().into_iter().chain(maintenance.delay()).min();
            if inbox
                .signal()
                .wait(current.watch.as_ref().map(Watch::handle), timeout)?
            {
                current.notified();
            }
        } else {
            inbox.signal().wait(None, maintenance.delay())?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hints_coalesce_for_a_quiet_quarter_second_but_flush_within_two_seconds() {
        let mut batch = Batch::default();
        let start = Instant::now();
        for n in 0..20 {
            let now = start + Duration::from_millis(100 * n);
            batch.hint(Changes::Paths(vec![PathBuf::from("a")]), now);
        }
        assert_eq!(batch.paths.len(), 1);
        assert_eq!(batch.delay(start), Some(MAX_DELAY));
        assert_eq!(batch.delay(start + MAX_DELAY), Some(Duration::ZERO));
    }

    #[test]
    fn overflow_and_repeated_invalidations_collapse_to_one_inventory() {
        let mut batch = Batch::default();
        for n in 0..MAX_PATHS + 2 {
            batch.hint(
                Changes::Paths(vec![PathBuf::from(n.to_string())]),
                Instant::now(),
            );
        }

        assert!(batch.scan);
        assert!(batch.paths.is_empty());
    }
}
