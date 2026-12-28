//! Measure notification through reducer invalidation with a live SQLite
//! connection. Run alone in a release test process on disposable data.

use super::*;
use crate::platform::watch::handles;

#[test]
#[ignore = "release only, 600 settings replacements and history reopenings"]
fn replace_while_watching() {
    if cfg!(debug_assertions) {
        panic!("run the isolated settings workload with --release and --test-threads=1");
    }

    with_history(|directory, home, file| {
        fs::write(&file, record(1)).unwrap();
        let mut state = AppState::default();
        let mut workers = local_worker(directory.clone(), &home);
        allow(&mut state, &mut workers);
        until(&mut state, &mut workers, |s| total(s) == Some(14_600));
        let original = state.prefs.clone();
        let path = directory.settings_path();
        let temp = path.with_file_name("external.tmp");
        let bytes = fs::read(&path).unwrap();
        let mut results = Vec::new();

        for run in 0..=5 {
            let before = handles();
            let mut timings = Vec::with_capacity(100);
            for _ in 0..100 {
                assert!(state.history.latest.as_ref().unwrap().watching);
                fs::write(&temp, &bytes).unwrap();
                let start = Instant::now();
                external_edit(|| fs::rename(&temp, &path));
                until(&mut state, &mut workers, |s| {
                    s.persistence.problem.is_some()
                });
                timings.push(start.elapsed());
                assert_eq!(state.persistence.problem, Some(Problem::Changed));
                assert!(state.history.latest.is_none() && state.history.plan().is_none());

                state.update(Event::Command(Command::ReloadPreferences), &[]);
                until(&mut state, &mut workers, AppState::settled);
                assert_eq!(state.persistence.reviewed(), Some((&original).into()));
                state.update(Event::Command(Command::ConfirmReload), &[]);
                until(&mut state, &mut workers, |s| total(s) == Some(14_600));
                assert_eq!(state.prefs, original);
            }

            timings.sort_unstable();
            let p95 = timings[94];
            let max = timings[99];
            println!(
                "fixture=settings run={run} events=100 p95={p95:?} max={max:?} handles={before}/{}",
                handles()
            );
            if run > 0 {
                results.push(p95);
            }
        }

        stop(workers);
        results.sort_unstable();
        println!(
            "fixture=settings p95_median={:?} p95_worst={:?}",
            results[2], results[4]
        );
    });
}
