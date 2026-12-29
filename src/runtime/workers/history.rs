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

use super::preferences::{AccountAccess, Changed, Settings, decode};
use super::{
    Job, Operation, Outcome, Preferences, Receiver, Reply, Sender, StartupAction, StartupResult,
    sources,
};
use crate::app::Event;
use crate::app::history::{Observation, Plan, Ticket};
use crate::domain::usage::{Digest, HistoryError};
use crate::platform::local::{Directory, SettingsStamp};
use crate::platform::watch::{Changes, Watch};
use crate::runtime::local::{History, Quarantine, clear_index, database_for_open, inspect_index};

const QUIET: Duration = Duration::from_millis(250);
const MAX_DELAY: Duration = Duration::from_secs(2);
const MAX_PATHS: usize = 128;

struct Follow {
    generation: u64,
    plan: Plan,
    cancel: Arc<AtomicBool>,
}

enum Directive {
    Follow(Follow),
    Stop,
}

#[derive(Default)]
pub(super) struct Shared {
    pub(super) account: AccountAccess,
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
    pub(super) fn set(&mut self, commands: &Sender<Job>, generation: u64, plan: Option<Plan>) {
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
            Directive::Follow(Follow {
                generation,
                plan,
                cancel: flag,
            })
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

    pub(super) fn close(&mut self, commands: &Sender<Job>) {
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
        let database = database_for_open(data.index_files().map_err(index_error)?)?;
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
    prefs: &Preferences,
    location: &impl Fn() -> io::Result<PathBuf>,
    previous: Digest,
    next: Digest,
) -> Result<(), HistoryError> {
    if !prefs.history_paused || prefs.history != Some(previous) {
        return Err(HistoryError::ScopeChanged);
    }

    // Keep the reviewed destination and its ancestors stable through deletion.
    let _root = sources::Root::approved(location, next)?;
    clear_index(directory)
}

type IndexStatus = Result<bool, HistoryError>;

/// Keep private index maintenance independent of Codex access. Preference
/// acknowledgments always leave the worker before a potentially slow probe.
#[derive(Default)]
struct Maintenance {
    quarantine: Quarantine,
    refresh: bool,
    cleared: Option<IndexStatus>,
    reported: Option<IndexStatus>,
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

    fn clear(&mut self, directory: &Directory, prefs: &Preferences) -> bool {
        self.preferences(Some(prefs));
        if !prefs.pending_cleanup || prefs.history.is_some() {
            return false;
        }

        let result = clear_index(directory);
        self.cleared = Some(result.map(|()| false));
        result.is_ok()
    }

    fn update(
        &mut self,
        directory: &Directory,
        settings: &Settings,
    ) -> Result<Option<IndexStatus>, Changed> {
        let status = if let Some(result) = self.cleared.take() {
            result
        } else if let Some(result) = self.probe(directory, settings)? {
            result
        } else {
            return Ok(None);
        };

        if self.reported == Some(status) {
            return Ok(None);
        }
        self.reported = Some(status);

        Ok(Some(status))
    }

    fn probe(
        &mut self,
        directory: &Directory,
        settings: &Settings,
    ) -> Result<Option<IndexStatus>, Changed> {
        let requested = std::mem::take(&mut self.refresh);
        let now = Timestamp::now();
        if !requested && self.quarantine.delay(now) != Some(Duration::ZERO) {
            return Ok(None);
        }

        // A scheduled expiry belongs to the same decision as the initial probe.
        let file = settings.active(directory)?;
        let prefs = decode(&file).map_err(|_| Changed)?;
        if prefs.pending_cleanup {
            *self = Self::default();
            return Ok(None);
        }

        let change = self.quarantine.check(directory, now);
        if prefs.history.is_some() {
            self.reported = None;
            return Ok(None);
        }
        if !requested && change == Ok(false) {
            return Ok(None);
        }

        Ok(Some(change.and_then(|_| inspect_index(directory))))
    }

    fn delay(&self) -> Option<Duration> {
        self.quarantine.delay(Timestamp::now())
    }
}

struct Local<L, R> {
    directory: Directory,
    location: L,
    registration: R,
    generation: u64,
    settings: Settings,
    scan: Option<Scan>,
    maintenance: Maintenance,
}

impl<L, R> Local<L, R>
where
    L: Fn() -> io::Result<PathBuf>,
    R: FnMut(StartupAction) -> StartupResult,
{
    fn follow(&mut self, follow: Follow, out: &Sender<Reply>) -> Result<(), Changed> {
        if follow.generation != self.generation || follow.cancel.load(Ordering::Acquire) {
            return Ok(());
        }

        let file = self.settings.active(&self.directory)?;
        let prefs = decode(&file).map_err(|_| Changed)?;
        if prefs.history_paused || prefs.history != Some(follow.plan.scope) {
            return Err(Changed);
        }

        let ticket = follow.plan.ticket;
        let result = if let Some(current) = &mut self.scan
            && !current.cancelled()
            && current.follow.plan.ticket.generation == ticket.generation
        {
            current.update(follow, &self.location)
        } else {
            drop(self.scan.take());
            Scan::start(follow, &self.location, &self.directory).map(|new| self.scan = Some(new))
        };
        if let Err(error) = result {
            self.scan = None;
            self.maintenance.refresh |= error == HistoryError::RebuildRequired;
            out.complete(Reply::HistoryFailed(ticket, error));
        }
        Ok(())
    }

    fn perform(
        &mut self,
        operation: Operation,
        account: &AccountAccess,
    ) -> Result<Outcome, Changed> {
        let directory = &self.directory;
        let outcome = match operation {
            Operation::Read | Operation::Apply => {
                let StartupResult::Observed(registration) =
                    (self.registration)(StartupAction::Check)
                else {
                    return Ok(Outcome::Failed);
                };
                let result = if operation == Operation::Read {
                    self.settings.read(directory)
                } else {
                    Ok(self.settings.apply(directory)?)
                };
                let prefs = result.as_ref().ok();
                self.maintenance.preferences(prefs);
                account.set(
                    prefs
                        .and_then(|p| p.account)
                        .map(|id| (self.generation, id)),
                );
                Outcome::Read(result, registration)
            }
            Operation::Review => Outcome::Reviewed(self.settings.review(directory)),
            Operation::Save(prefs) => {
                let saved = self.settings.save(directory, &prefs)?;
                if saved {
                    self.maintenance.preferences(Some(&prefs));
                    account.set(prefs.account.map(|id| (self.generation, id)));
                }
                Outcome::Saved(saved)
            }
            Operation::Inspect(_) => {
                let _file = self.settings.active(directory)?;
                Outcome::Location(sources::inspect())
            }
            Operation::Folder(_) => {
                let _file = self.settings.active(directory)?;
                Outcome::Folder(
                    (self.location)()
                        .map_err(|_| HistoryError::ScopeChanged)
                        .and_then(|path| sources::history_folder(&path)),
                )
            }
            Operation::Startup(action) => {
                let file = self.settings.active(directory)?;
                let result = (self.registration)(action);
                // An absent settings file cannot be pinned against creation.
                if file.stamp == SettingsStamp::Missing {
                    self.settings.active(directory)?;
                }
                Outcome::Startup(result)
            }
            Operation::Rebuild { previous, next } => {
                self.scan = None;
                let file = self.settings.active(directory)?;
                let prefs = decode(&file).map_err(|_| Changed)?;
                let result = rebuild(directory, &prefs, &self.location, previous, next);
                if result.is_ok() {
                    self.maintenance = Maintenance::default();
                }
                Outcome::Rebuilt(result)
            }
            Operation::ClearIndex => {
                self.scan = None;
                let file = self.settings.active(directory)?;
                let prefs = decode(&file).map_err(|_| Changed)?;
                Outcome::Cleared(self.maintenance.clear(directory, &prefs))
            }
        };
        Ok(outcome)
    }

    fn prepare(
        &mut self,
        inbox: &Receiver<Job>,
        out: &Sender<Reply>,
        shared: &Shared,
    ) -> Result<bool, Changed> {
        self.settings.observe(&self.directory)?;
        let request = shared
            .desired
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        match request {
            Some(Directive::Follow(follow)) => self.follow(follow, out)?,
            Some(Directive::Stop) => self.scan = None,
            None => {}
        }

        while let Ok(job) = inbox.try_recv() {
            if job.generation != self.generation {
                continue;
            }

            let outcome = self.perform(job.operation, &shared.account)?;
            if !out.complete(Reply::Preferences(outcome)) {
                return Ok(false);
            }
        }

        if shared.closed.load(Ordering::Acquire) {
            return Ok(false);
        }
        if let Some(status) = self.maintenance.update(&self.directory, &self.settings)? {
            return Ok(out.complete(Reply::IndexStatus(status)));
        }
        Ok(true)
    }

    fn step(
        &mut self,
        inbox: &Receiver<Job>,
        out: &Sender<Reply>,
        shared: &Shared,
    ) -> io::Result<()> {
        let settings = self.settings.handle();
        let Some(current) = &mut self.scan else {
            inbox
                .signal()
                .wait(None, settings, self.maintenance.delay())?;
            return Ok(());
        };

        if current.cancelled() {
            self.scan = None;
            return Ok(());
        }
        if let Err(error) = current.step(shared, out) {
            let ticket = current.follow.plan.ticket;
            self.scan = None;
            if error == HistoryError::RebuildRequired {
                let _ = self.directory.quarantine_index();
                self.maintenance.refresh = true;
            }
            out.complete(Reply::HistoryFailed(ticket, error));
            return Ok(());
        }

        let timeout = current
            .delay()
            .into_iter()
            .chain(self.maintenance.delay())
            .min();
        let history = current.watch.as_ref().map(Watch::handle);
        if inbox.signal().wait(history, settings, timeout)? {
            current.notified();
        }
        Ok(())
    }
}

pub(super) fn serve(
    directory: Directory,
    inbox: Receiver<Job>,
    out: &Sender<Reply>,
    shared: &Shared,
    registration: impl FnMut(StartupAction) -> StartupResult,
    location: impl Fn() -> io::Result<PathBuf>,
) -> io::Result<()> {
    let mut local = Local {
        directory,
        location,
        registration,
        generation: 0,
        settings: Settings::default(),
        scan: None,
        maintenance: Maintenance::default(),
    };

    while !shared.closed.load(Ordering::Acquire) {
        match local.prepare(&inbox, out, shared) {
            Ok(false) => break,
            Ok(true) => local.step(&inbox, out, shared)?,
            Err(Changed) => {
                // Invalidate queued commands even when a user action raced
                // the notification. Only the UI that saw this reply can retry.
                local.generation = local
                    .generation
                    .checked_add(1)
                    .ok_or(io::ErrorKind::Other)?;
                shared.account.set(None);
                local.scan = None;
                local.maintenance = Maintenance::default();
                local.settings = Settings::default();
                if !out.complete(Reply::SettingsChanged(local.generation)) {
                    break;
                }
            }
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
        let hint = || Changes::Paths(vec![PathBuf::from("a")]);
        batch.hint(hint(), start);
        batch.hint(hint(), start + Duration::from_millis(100));
        assert_eq!(batch.delay(start), Some(Duration::from_millis(350)));

        for n in 2..20 {
            let now = start + Duration::from_millis(100 * n);
            batch.hint(hint(), now);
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
