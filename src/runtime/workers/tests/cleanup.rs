//! Exercise the real local mailbox with no source location or account access.

use super::*;

fn isolated(directory: &Directory) -> Workers {
    Workers::with_location(
        directory.clone(),
        |_| Some(false),
        || panic!("index maintenance must not resolve a Codex home"),
    )
    .unwrap()
}

fn receive(workers: &mut Workers, minimum: usize) -> Vec<Event> {
    let deadline = Instant::now() + Duration::from_secs(12);
    let mut replies = Vec::new();
    loop {
        replies.extend(workers.drain());
        if replies.len() >= minimum {
            return replies;
        }

        let left = deadline
            .checked_duration_since(Instant::now())
            .expect("worker stalled");
        workers.signal().wait(None, Some(left)).unwrap();
    }
}

fn submit(workers: &mut Workers, operation: Operation, count: usize) -> Vec<Event> {
    assert!(matches!(
        workers.submit(operation),
        Some(Event::Accepted(_))
    ));
    receive(workers, count)
}

#[test]
fn missing_settings_report_an_orphan_after_read_and_after_authorized_removal() {
    fixture("orphan", |directory| {
        let path = directory.database().unwrap().with_file_name("index.key");
        fs::write(&path, b"synthetic unreadable key").unwrap();
        let mut workers = isolated(&directory);

        let read = submit(&mut workers, Operation::Read, 2);
        assert!(matches!(
            read.as_slice(),
            [
                Event::Completed(Outcome::Read(Ok(_), _)),
                Event::IndexStatus(Ok(true))
            ]
        ));
        assert!(directory.read_settings().unwrap().is_none());

        // Rechecking unchanged files must not publish the same status again.
        let saved = submit(&mut workers, Operation::Save(Box::default()), 1);
        assert!(matches!(
            saved.as_slice(),
            [Event::Completed(Outcome::Saved(true))]
        ));
        let refused = submit(&mut workers, Operation::ClearIndex, 1);
        assert!(matches!(
            refused.as_slice(),
            [Event::Completed(Outcome::Cleared(false))]
        ));
        assert!(path.exists());

        let pending = Preferences {
            pending_cleanup: true,
            ..Default::default()
        };
        let saved = submit(&mut workers, Operation::Save(Box::new(pending)), 1);
        assert!(matches!(
            saved.as_slice(),
            [Event::Completed(Outcome::Saved(true))]
        ));
        let cleared = submit(&mut workers, Operation::ClearIndex, 2);
        assert!(matches!(
            cleared.as_slice(),
            [
                Event::Completed(Outcome::Cleared(true)),
                Event::IndexStatus(Ok(false))
            ]
        ));
        assert!(!path.exists());
        stop(workers);
    });
}

#[test]
fn recovery_reports_preserved_files_and_never_adopts_a_newer_index() {
    fixture("orphan-recovery", |directory| {
        let path = directory.database().unwrap();
        rusqlite::Connection::open(&path)
            .unwrap()
            .execute_batch("PRAGMA user_version=9")
            .unwrap();
        let original = fs::read(&path).unwrap();
        directory.write_settings(br#"{"version":50}"#).unwrap();
        let mut workers = isolated(&directory);

        let read = submit(&mut workers, Operation::Read, 1);
        assert!(matches!(
            read.as_slice(),
            [Event::Completed(Outcome::Read(Err(ReadError::Newer), _))]
        ));
        let saved = submit(&mut workers, Operation::Save(Box::default()), 2);
        assert!(matches!(
            saved.as_slice(),
            [
                Event::Completed(Outcome::Saved(true)),
                Event::IndexStatus(Err(HistoryError::NewerIndex))
            ]
        ));

        let pending = Preferences {
            pending_cleanup: true,
            ..Default::default()
        };
        let saved = submit(&mut workers, Operation::Save(Box::new(pending)), 1);
        assert!(matches!(
            saved.as_slice(),
            [Event::Completed(Outcome::Saved(true))]
        ));
        let cleared = submit(&mut workers, Operation::ClearIndex, 2);
        assert!(matches!(
            cleared.as_slice(),
            [
                Event::Completed(Outcome::Cleared(false)),
                Event::IndexStatus(Err(HistoryError::NewerIndex))
            ]
        ));
        assert_eq!(fs::read(path).unwrap(), original);
        stop(workers);
    });
}

#[test]
fn an_active_scope_suppresses_orphan_status_and_shutdown_discards_a_late_result() {
    fixture("orphan-scoped", |directory| {
        let scoped = Preferences {
            history: Some([7; 32]),
            ..Default::default()
        };
        assert!(save(&directory, &scoped));
        let mut workers = isolated(&directory);

        let read = submit(&mut workers, Operation::Read, 1);
        assert!(matches!(
            read.as_slice(),
            [Event::Completed(Outcome::Read(Ok(_), _))]
        ));
        let saved = submit(&mut workers, Operation::Save(Box::default()), 2);
        assert!(matches!(
            saved.as_slice(),
            [
                Event::Completed(Outcome::Saved(true)),
                Event::IndexStatus(Ok(false))
            ]
        ));

        assert!(workers.out.complete(Reply::IndexStatus(Ok(true))));
        stop(workers);
    });
}

#[test]
#[ignore = "Wait for the five-second monotonic clock check on two disposable workers"]
fn quarantine_expiry_wakes_an_idle_worker_without_access_to_codex() {
    fn prepare(directory: &Directory) -> (PathBuf, PathBuf) {
        use std::time::SystemTime;

        let path = directory.database().unwrap();
        let _key = directory.index_key().unwrap();
        fs::write(&path, b"synthetic damaged index").unwrap();
        let modified = SystemTime::now() - Duration::from_secs(36 * 86_400);
        fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(modified)
            .unwrap();
        directory.quarantine_index().unwrap();

        (
            path.with_file_name("usage.sqlite3.invalid"),
            path.with_file_name("index.key"),
        )
    }

    fixture("orphan-expiry", |directory| {
        fixture("orphan-protected", |newer| {
            let settings = br#"{"version":50,"new-data":"fixture-sentinel"}"#;
            newer.write_settings(settings).unwrap();
            let (archive, key) = prepare(&directory);
            let (protected, retained_key) = prepare(&newer);
            let mut control = isolated(&newer);
            let blocked = submit(&mut control, Operation::Read, 1);
            assert!(matches!(
                blocked.as_slice(),
                [Event::Completed(Outcome::Read(Err(ReadError::Newer), _))]
            ));

            let mut worker = isolated(&directory);
            let start = Instant::now();
            let read = submit(&mut worker, Operation::Read, 2);
            assert!(matches!(
                read.as_slice(),
                [
                    Event::Completed(Outcome::Read(Ok(_), _)),
                    Event::IndexStatus(Ok(true))
                ]
            ));
            assert!(archive.exists() && key.exists());

            let expired = receive(&mut worker, 1);
            let elapsed = start.elapsed();
            assert!(matches!(
                expired.as_slice(),
                [Event::IndexStatus(Ok(false))]
            ));
            assert!(elapsed >= Duration::from_secs(5));
            assert!(!archive.exists() && !key.exists());
            assert!(protected.exists() && retained_key.exists());
            assert_eq!(newer.read_settings().unwrap().unwrap(), settings);
            assert!(directory.read_settings().unwrap().is_none());
            assert!(control.drain().is_empty());
            println!("Quarantine expiry observed after {elapsed:?}");
            stop(worker);
            stop(control);
        });
    });
}
