use std::fs;
use std::io::Write;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::System::Threading::WaitForSingleObject;

use super::*;
use crate::history_fixture::Fixture;

fn signaled(watch: &Watch, limit: u32) -> bool {
    let event = HANDLE(watch.handle().as_raw_handle());
    // SAFETY: the watch retains its waitable event until the bounded wait returns.
    let outcome = unsafe { WaitForSingleObject(event, limit) };
    assert!(matches!(outcome, WAIT_OBJECT_0 | WAIT_TIMEOUT));

    outcome == WAIT_OBJECT_0
}

fn until(watch: &mut Watch, expected: impl Fn(&Changes) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if signaled(watch, 500) && expected(&watch.drain().unwrap()) {
            return;
        }
    }

    panic!("expected change did not arrive");
}

#[test]
fn arm_before_inventory_and_filter_unrelated_home_writes() {
    let files = Fixture::new();
    let sessions = files.0.join("sessions");
    let archive = files.0.join("archived_sessions");
    fs::create_dir(&archive).unwrap();
    fs::create_dir_all(sessions.join("2026/12")).unwrap();
    let path = sessions.join("2026/12/rollout-synthetic.jsonl");
    fs::write(&path, "first\n").unwrap();
    let mut watch = Watch::start(&files.0).unwrap();

    fs::write(files.0.join("app-server-fixture.log"), "private").unwrap();
    assert!(!signaled(&watch, 75));

    let mut writer = fs::OpenOptions::new().append(true).open(&path).unwrap();
    writer.write_all(b"second\n").unwrap();
    drop(writer);
    until(
        &mut watch,
        |change| matches!(change, Changes::Paths(paths) if paths.contains(&path)),
    );

    let other = archive.join("rollout-synthetic.jsonl.zst");
    fs::write(&other, "archive").unwrap();
    until(
        &mut watch,
        |change| matches!(change, Changes::Paths(paths) if paths.contains(&other)),
    );
}

#[test]
fn root_removal_and_recreation_rearm_the_new_directory() {
    let files = Fixture::new();
    let sessions = files.0.join("sessions");
    let mut watch = Watch::start(&files.0).unwrap();

    assert!(!sessions.exists());
    fs::create_dir(&sessions).unwrap();
    until(&mut watch, |change| matches!(change, Changes::Reconcile));

    fs::remove_dir(&sessions).unwrap();
    until(&mut watch, |change| matches!(change, Changes::Reconcile));

    fs::create_dir(&sessions).unwrap();
    until(&mut watch, |change| matches!(change, Changes::Reconcile));
    let path = sessions.join("rollout-synthetic.jsonl");
    fs::write(&path, "new root").unwrap();
    until(
        &mut watch,
        |change| matches!(change, Changes::Paths(paths) if paths.contains(&path)),
    );
}

#[test]
fn notification_backlog_requests_inventory_and_keeps_watching() {
    let files = Fixture::new();
    let sessions = files.0.join("sessions");
    fs::create_dir(&sessions).unwrap();
    let mut watch = Watch::start(&files.0).unwrap();

    // Leave the first completion pending while NTFS queues more than one 16 KiB buffer.
    for i in 0..300 {
        let path = sessions.join(format!("rollout-synthetic-long-filename-{i:04}.jsonl"));
        fs::write(path, "burst").unwrap();
    }
    until(&mut watch, |change| matches!(change, Changes::Reconcile));

    let path = sessions.join("rollout-final.jsonl");
    fs::write(&path, "tail").unwrap();
    until(
        &mut watch,
        |change| matches!(change, Changes::Paths(paths) if paths.contains(&path)),
    );
}

#[test]
fn dropping_inflight_requests_releases_directories_and_callbacks() {
    let files = Fixture::new();
    let sessions = files.0.join("sessions");

    for n in 0..50 {
        fs::create_dir(&sessions).unwrap();
        let watch = Watch::start(&files.0).unwrap();
        let path = sessions.join("rollout-racing.jsonl");
        if n % 2 == 0 {
            fs::write(&path, "race").unwrap();
        }
        drop(watch);

        if path.exists() {
            fs::remove_file(&path).unwrap();
        }
        fs::remove_dir(&sessions).unwrap();
    }
}

fn notification(name: &str) -> Vec<u8> {
    let bytes: Vec<_> = name.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let mut record = Vec::new();
    record.extend_from_slice(&0_u32.to_le_bytes());
    record.extend_from_slice(&FILE_ACTION_MODIFIED.0.to_le_bytes());
    record.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
    record.extend_from_slice(&bytes);

    record
}

#[test]
fn only_known_index_records_can_skip_the_settings_check() {
    for path in index_names() {
        assert!(!changes_settings(&notification(path)));
    }

    for path in [
        "settings.json",
        "SETTINGS.JSON",
        "SETTIN~1.JSO",
        "folder",
        "usage.sqlite3:stream",
        "usage.sqlite3-journal\0",
    ] {
        assert!(changes_settings(&notification(path)));
    }
    assert!(changes_settings(&[]));
    assert!(changes_settings(&[0; 11]));
    let mut unknown_action = notification("usage.sqlite3");
    unknown_action[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(changes_settings(&unknown_action));

    let mut batch = notification("usage.sqlite3-journal");
    let offset = batch.len().next_multiple_of(4);
    batch.resize(offset, 0);
    batch[..4].copy_from_slice(&(offset as u32).to_le_bytes());
    batch.extend_from_slice(&notification("settings.json"));
    assert!(changes_settings(&batch));
}

#[test]
fn malformed_or_empty_completions_never_become_paths() {
    let root = Path::new(r"C:\fixture\sessions");
    let mut hints = Vec::new();

    for bytes in [
        vec![],
        vec![0; 9],
        notification(r"..\other.jsonl"),
        notification(r"C:\absolute.jsonl"),
        notification("stream:bad.jsonl"),
        notification("nul\0name.jsonl"),
    ] {
        assert!(!decode(root, false, &bytes, &mut hints));
    }
    assert!(hints.is_empty());

    let mut invalid_length = notification("rollout.jsonl");
    invalid_length[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(!decode(root, false, &invalid_length, &mut hints));
    assert!(hints.is_empty());

    let name = "rollout-synthetic.jsonl";
    assert!(decode(root, false, &notification(name), &mut hints));
    assert!(decode(root, false, &notification(name), &mut hints));
    assert_eq!(hints, vec![root.join(name)]);
}
