//! Opt-in Windows 11 input-to-display lab. See docs/verification/first-frame.md.

#[path = "first_frame/clock.rs"]
mod clock;
#[path = "first_frame/output.rs"]
mod output;
#[path = "first_frame/window.rs"]
mod window;

use std::collections::BTreeMap;
use std::mem::DropGuard;
use std::sync::Arc;
use std::sync::atomic::{
    AtomicBool, AtomicU8, AtomicU64,
    Ordering::{AcqRel, Acquire, Release},
};
use std::thread;
use std::time::{Duration, Instant};

use super::{Ui, Workers};
use crate::app::{AppState, Command};
use crate::domain::period::Period;
use crate::platform::dispatcher::Dispatcher;
use crate::platform::window::{Event, Key};
use clock::{Target, frequency, now};
use output::{Focus, Output, Update};
use window::{Background, Widget};

const ROWS: usize = 80_000;
const TOKENS: u64 = ROWS as u64 * 14_600;
const RUNS: usize = 5;
const INPUTS: usize = 140;
const DELAY: Duration = Duration::from_millis(75);
const LIMIT: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Input {
    Open = 1,
    Left,
    Tab,
}

#[derive(Default)]
struct Marks {
    tokens: AtomicU64,
    finished: AtomicBool,
    expected: AtomicU8,
    interrupted: AtomicBool,
    delay: AtomicBool,
    dispatch: AtomicU64,
    draw: AtomicU64,
}

impl Marks {
    fn send(&self, widget: Widget, input: Input) -> u64 {
        assert!(
            !self.interrupted.load(Acquire),
            "unplanned input during trial"
        );
        self.dispatch.store(0, Release);
        self.draw.store(0, Release);
        assert_eq!(self.expected.swap(input as u8, AcqRel), 0);
        match input {
            Input::Open => widget.reset(),
            Input::Left => widget.key(false),
            Input::Tab => widget.key(true),
        }
    }
}

/// Only installed on this trial's STA. No hooks, input injection or recording in the app.
pub(super) struct Probe {
    pub(super) worker: Option<Workers>,
    marks: Arc<Marks>,
    waiting: Option<Command>,
}

impl Probe {
    pub(super) fn progress(&self, state: &AppState) {
        if state.exiting {
            return;
        }
        assert!(state.connection.bound.is_none() && state.history.problem.is_none());
        let Some(observation) = &state.history.latest else {
            return;
        };
        let summary = &observation.summaries[Period::SevenDays.index()];
        assert!(observation.watching && summary.gaps.is_empty());
        let count = summary.totals.map_or(0, |t| t.tokens);
        self.marks.tokens.store(count, Release);
        if !summary.indexing {
            assert_eq!(count, TOKENS);
            self.marks.finished.store(true, Release);
        }
    }

    pub(super) fn input(&mut self, event: &Event) -> bool {
        // Never allow an incidental click, menu or automation action to start a real workflow.
        let input = match event {
            Event::TrayOpen { keyboard: true } => Input::Open,
            Event::Key(Key::Tab(true)) => Input::Tab,
            Event::Key(Key::Arrow(false)) => Input::Left,
            Event::Exit => return true,
            Event::Display | Event::Session(_) | Event::Suspend(_) => {
                self.marks.interrupted.store(true, Release);
                return true;
            }
            Event::Key(_)
            | Event::Menu(_)
            | Event::Pointer(..)
            | Event::Automation(_)
            | Event::Wheel(_)
            | Event::Pan(_)
            | Event::Review(..)
            | Event::TrayOpen { keyboard: false } => {
                self.marks.interrupted.store(true, Release);
                return false;
            }
            _ => return true,
        };
        if self.marks.expected.swap(0, AcqRel) != input as u8 {
            self.marks.interrupted.store(true, Release);
            return false;
        }
        self.marks.dispatch.store(now(), Release);
        self.waiting = match input {
            Input::Tab => Some(Command::Collapse),
            Input::Open => Some(Command::Account),
            Input::Left => None,
        };
        if input == Input::Tab && self.marks.delay.swap(false, AcqRel) {
            thread::sleep(DELAY);
        }
        true
    }

    pub(super) fn rendered(&mut self, focus: Option<Command>) {
        if let Some(expected) = self.waiting.take() {
            assert_eq!(focus, Some(expected));
            self.marks.draw.store(now(), Release);
        }
    }
}

fn wait_for(what: &str, ready: impl Fn() -> bool) {
    let start = Instant::now();
    while !ready() {
        assert!(start.elapsed() < Duration::from_secs(20), "timeout: {what}");
        thread::sleep(Duration::from_millis(5));
    }
}

struct Trial {
    widget: Widget,
    marks: Arc<Marks>,
    output: Output,
    background: Background,
}

struct Pending {
    before: u64,
    end: u64,
    sent: u64,
    dispatch: u64,
    draw: u64,
    previous: u64,
    update: u64,
    until: u64,
}

impl Pending {
    fn resolve(self, target: &Target) -> Result<Times, Rejected> {
        let frame = target.displayed(&self)?;
        Ok([
            self.dispatch,
            self.draw,
            frame.start,
            frame.present,
            self.update,
            frame.displayed,
        ]
        .map(|t| t - self.sent))
    }
}

impl Trial {
    fn open(widget: Widget, marks: Arc<Marks>, moving: bool) -> Self {
        wait_for("first partial import", || marks.tokens.load(Acquire) > 0);
        marks.send(widget, Input::Open);
        thread::sleep(Duration::from_millis(400));
        let bounds = widget.bounds();
        let background = Background::new(bounds, moving);
        let output = Output::open(widget, bounds);
        let mut trial = Self {
            widget,
            marks,
            output,
            background,
        };
        trial.wait_account();
        trial
    }

    fn wait_account(&mut self) {
        let start = Instant::now();
        loop {
            self.background.step();
            if let Some(update) = self.output.next(10)
                && update.focus == Focus::Account
            {
                return;
            }
            assert!(start.elapsed() < LIMIT, "missing Account focus signature");
        }
    }

    fn no_op(&mut self) -> Option<usize> {
        let start = self.marks.send(self.widget, Input::Left);
        let mut updates = 0;
        let mut complete = true;
        while now() - start < frequency() / 8 {
            self.background.step();
            if let Some(update) = self.output.next(8)
                && update.time > start
            {
                assert_eq!(update.focus, Focus::Account, "no-op changed the header");
                complete &= update.count == 1;
                updates += 1;
            }
        }
        assert!(
            self.marks.dispatch.load(Acquire) >= start,
            "no-op was never dispatched"
        );
        complete.then_some(updates)
    }

    fn change(&mut self, input: Input) -> Result<Pending, Rejected> {
        self.widget.check(self.output.bounds);
        let (from, to) = match input {
            Input::Open => (Focus::Collapse, Focus::Account),
            Input::Tab => (Focus::Account, Focus::Collapse),
            Input::Left => unreachable!(),
        };
        let before = Target::completed();
        let sent = self.marks.send(self.widget, input);
        let start = Instant::now();
        let change = first_change(sent, from, to, || {
            assert!(start.elapsed() < LIMIT, "no changed frame");
            self.background.step();
            self.output.next(8)
        });
        let end = Target::created();
        Target::pace();
        let until = now();
        let draw = self.marks.draw.load(Acquire);
        let dispatch = self.marks.dispatch.load(Acquire);
        let (previous, update) = change?;
        if dispatch < sent || draw < dispatch {
            Err(Rejected::Ordering)
        } else {
            Ok(Pending {
                before,
                end,
                sent,
                dispatch,
                draw,
                previous,
                update,
                until,
            })
        }
    }

    fn tab(
        &mut self,
        baseline: &mut Result<Pending, Rejected>,
    ) -> Result<Times, (Input, Rejected)> {
        // On a static desktop the completed statistics can arrive with the *next*
        // composition. Both the reset and Tab must have been displayed before the
        // following input. Never substitute that later frame's timestamp.
        let sample = self.change(Input::Tab);
        let reset = std::mem::replace(baseline, self.change(Input::Open));
        let target = &self.output.target;
        reset
            .and_then(|r| r.resolve(target))
            .map_err(|reason| (Input::Open, reason))?;
        sample
            .and_then(|s| s.resolve(target))
            .map_err(|reason| (Input::Tab, reason))
    }

    fn series(&mut self, controls: bool) -> Series {
        let mut series = Series::default();
        if controls {
            series.no_op = self.no_op();
        }
        // Prime the alternating pair. The first measured input needs a verified reset too.
        let _ = self.change(Input::Tab);
        let mut baseline = self.change(Input::Open);
        if controls {
            self.marks.delay.store(true, Release);
            let control = self.tab(&mut baseline);
            if let Ok(times) = control {
                assert!(times[1] - times[0] >= frequency() * DELAY.as_millis() as u64 / 1000);
                series.delayed = Some(times[DISPLAY]);
            }
            println!(
                "no_op_updates={:?} delayed_ms={:.3?}",
                series.no_op,
                control.map(|t| ms(t[DISPLAY]))
            );
        }
        let period = self.output.target.period();
        for i in 0..INPUTS {
            // Spread Tab over a refresh cycle instead of issuing it on every clock tick.
            let phase = (i * 13 % 20) as u32;
            thread::sleep(period * phase / 20);
            match self.tab(&mut baseline) {
                Ok(times) => series.samples.push(times),
                Err(reason) => *series.drops.entry(reason).or_default() += 1,
            }
        }
        assert!(!self.marks.interrupted.load(Acquire), "unplanned input");
        series
    }

    fn run(&mut self) -> [Series; 2] {
        let first = self.marks.tokens.load(Acquire);
        assert!(first > 0 && first < TOKENS);
        let loaded = self.series(true);
        let last = self.marks.tokens.load(Acquire);
        assert!(
            first < last && last < TOKENS,
            "need active import throughout the series"
        );
        wait_for("more busy progress after the last display", || {
            self.marks.tokens.load(Acquire) > last
        });
        let after = self.marks.tokens.load(Acquire);
        assert!(
            after < TOKENS && !self.marks.finished.load(Acquire),
            "import ended too early"
        );
        println!("partial_tokens={first}..{after}");
        wait_for("exact final history total", || {
            self.marks.finished.load(Acquire)
        });
        let idle = self.series(false);
        [loaded, idle]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Rejected {
    Accumulated,
    Ambiguous,
    Ordering,
    Statistics,
    NoPresent,
    Competing,
    Skew,
    Incomplete,
    Late,
}

/// Continue until the expected signature even on rejection, so the next reset
/// begins in a known state. A later clean frame cannot repair a gap.
fn first_change(
    sent: u64,
    from: Focus,
    to: Focus,
    mut next: impl FnMut() -> Option<Update>,
) -> Result<(u64, u64), Rejected> {
    let mut previous = sent;
    let mut rejected = None;
    loop {
        let Some(frame) = next() else { continue };
        if frame.time <= sent && previous == sent {
            assert_eq!(frame.focus, from);
            continue;
        }
        if frame.time <= previous {
            rejected.get_or_insert(Rejected::Ordering);
        }
        if frame.count != 1 {
            rejected.get_or_insert(Rejected::Accumulated);
        }
        if frame.focus == to {
            return rejected.map_or(Ok((previous, frame.time)), Err);
        }
        if frame.focus != from {
            rejected.get_or_insert(Rejected::Ambiguous);
        }
        previous = frame.time;
    }
}

#[test]
fn earlier_ambiguity_or_an_accumulated_image_invalidates_the_first_change() {
    let observe = |focus, count| {
        let mut frames = [
            Update {
                time: 11,
                focus,
                count,
            },
            Update {
                time: 12,
                focus: Focus::Collapse,
                count: 1,
            },
        ]
        .into_iter();
        first_change(10, Focus::Account, Focus::Collapse, || {
            Some(frames.next().unwrap())
        })
    };
    assert_eq!(observe(Focus::Account, 1), Ok((11, 12)));
    assert_eq!(observe(Focus::Collapse, 1), Ok((10, 11)));
    assert_eq!(observe(Focus::Account, 2), Err(Rejected::Accumulated));
    assert_eq!(observe(Focus::Collapse, 2), Err(Rejected::Accumulated));
    assert_eq!(observe(Focus::Unknown, 1), Err(Rejected::Ambiguous));
}

const PHASES: [&str; 6] = [
    "dispatch", "draw", "compose", "present", "desktop", "display",
];
const DISPLAY: usize = PHASES.len() - 1;
type Times = [u64; PHASES.len()];

#[derive(Default)]
struct Series {
    samples: Vec<Times>,
    drops: BTreeMap<(Input, Rejected), usize>,
    no_op: Option<usize>,
    delayed: Option<u64>,
}

fn ms(ticks: u64) -> f64 {
    ticks as f64 * 1000.0 / frequency() as f64
}

fn summary(values: impl Iterator<Item = u64>) -> [f64; 3] {
    let mut sorted: Vec<_> = values.collect();
    sorted.sort_unstable();
    let n = sorted.len();
    let median = (ms(sorted[(n - 1) / 2]) + ms(sorted[n / 2])) / 2.0;
    [
        median,
        ms(sorted[(95 * n).div_ceil(100) - 1]),
        ms(sorted[n - 1]),
    ]
}

fn report(name: &str, runs: &[Series]) {
    let count = runs.iter().map(|r| r.samples.len()).sum::<usize>();
    let mut dropped = BTreeMap::new();
    for series in runs {
        for (&reason, &n) in &series.drops {
            *dropped.entry(reason).or_insert(0usize) += n;
        }
    }
    assert_eq!(count + dropped.values().sum::<usize>(), INPUTS * RUNS);
    println!("case={name} valid={count} dropped={dropped:?}");
    assert!(
        runs.iter().all(|r| r.samples.len() >= 100),
        "insufficient valid input events"
    );
    for (i, phase) in PHASES.iter().enumerate() {
        let [median, p95, worst] =
            summary(runs.iter().flat_map(|r| r.samples.iter().map(|t| t[i])));
        println!("phase={phase} median_ms={median:.3} p95_ms={p95:.3} worst_ms={worst:.3}");
    }
    let skew = runs.iter().flat_map(|r| &r.samples).map(|t| t[4] - t[3]);
    let [median, p95, worst] = summary(skew);
    println!("present_to_desktop_ms={median:.3}/{p95:.3}/{worst:.3}");
    let mut p95: Vec<_> = runs
        .iter()
        .map(|r| summary(r.samples.iter().map(|t| t[DISPLAY]))[1])
        .collect();
    p95.sort_by(f64::total_cmp);
    println!(
        "run_p95_median_ms={:.3} run_p95_worst_ms={:.3} all_below_50_ms={}",
        p95[RUNS / 2],
        p95[RUNS - 1],
        p95[RUNS - 1] < 50.0
    );
}

fn measure(moving: bool, run: usize) -> [Series; 2] {
    Workers::with_import(ROWS, |worker, bytes| {
        let _dispatcher = Dispatcher::new().unwrap();
        let mut ui = Ui::new(None, true).unwrap();
        assert!(!ui.display.contrast && !ui.session.blocked());
        let widget = Widget::new(ui.host.hwnd(), ui.host.widget());
        let marks = Arc::<Marks>::default();
        ui.frame_probe = Some(Probe {
            worker: Some(worker),
            marks: Arc::clone(&marks),
            waiting: None,
        });
        println!("moving={moving} run={run} rows={ROWS} bytes={bytes}");
        thread::scope(|scope| {
            let driver = scope.spawn(move || {
                let _guard = DropGuard::new(widget, Widget::close);
                Trial::open(widget, marks, moving).run()
            });
            ui.run(None).unwrap();
            driver.join().unwrap()
        })
    })
}

#[test]
#[ignore = "private unlocked Windows 11 console, 100% primary, explicit opt-in and release only"]
fn during_import() {
    if cfg!(debug_assertions) {
        panic!("run the frame lab with --release");
    }
    assert!(
        std::env::var("WINPROMPT_FRAME_LAB").as_deref() == Ok("private"),
        "confirm a private recording environment first"
    );
    for moving in [false, true] {
        let mut results = [Vec::new(), Vec::new()];
        for run in 0..=RUNS {
            for (i, series) in measure(moving, run).into_iter().enumerate() {
                let display = (series.samples.len() >= 100)
                    .then(|| summary(series.samples.iter().map(|t| t[DISPLAY])));
                let case = ["import", "indexed"][i];
                println!(
                    "case={case} valid={} dropped={:?} display_ms={display:.3?}",
                    series.samples.len(),
                    series.drops
                );
                if run > 0 {
                    results[i].push(series);
                }
            }
        }
        println!("moving={moving} runs={RUNS} warmup=excluded");
        assert!(
            results[0].iter().any(|r| r.delayed.is_some()),
            "missing delayed control"
        );
        assert!(
            results[0]
                .iter()
                .any(|r| r.no_op.is_some_and(|n| !moving || n > 0)),
            "missing no-op control"
        );
        report("import", &results[0]);
        report("indexed", &results[1]);
    }
}
