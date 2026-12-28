use std::fs;
use std::io::Write;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);

        let path = std::env::temp_dir().join(format!(
            "WinPrompt-local-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn path(&self) -> PathBuf {
        self.0.join("private")
    }

    fn directory(&self) -> Directory {
        Instance::at(&self.path()).unwrap().unwrap().directory()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        assert_eq!(self.0.parent().unwrap(), std::env::temp_dir());
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn exclusive_instance_lock_survives_a_stale_lock_file() {
    let fixture = Fixture::new();
    let first = fixture.directory();
    let worker = first.clone();
    drop(first);

    assert!(Instance::at(&fixture.path()).unwrap().is_none());
    drop(worker);

    assert!(Instance::at(&fixture.path()).unwrap().is_some());
}

#[test]
fn rejects_network_device_and_relative_locations_before_opening() {
    for path in [
        r"\\example\share\path",
        r"\\?\C:\path",
        r"\\.\pipe\file",
        "relative",
        "C:path",
        r"C:\folder\..\parent",
        r"C:\folder:stream",
        r"C:\alias.",
    ] {
        assert!(require_local(Path::new(path)).is_err());
    }
}

#[test]
fn settings_are_created_replaced_and_read_with_a_hard_limit() {
    let fixture = Fixture::new();
    let directory = fixture.directory();
    assert!(directory.read_settings().unwrap().is_none());

    directory.write_settings(b"first").unwrap();
    assert_eq!(directory.read_settings().unwrap().unwrap(), b"first");

    let bytes = vec![b'x'; SETTINGS_LIMIT];
    directory.write_settings(&bytes).unwrap();
    assert_eq!(directory.read_settings().unwrap().unwrap(), bytes);

    let oversized = vec![b'y'; SETTINGS_LIMIT + 1];
    assert!(directory.write_settings(&oversized).is_err());
    assert_eq!(directory.read_settings().unwrap().unwrap(), bytes);

    fs::write(fixture.path().join(SETTINGS), &oversized).unwrap();
    assert_eq!(
        directory.read_settings().unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    assert_eq!(fs::read(fixture.path().join(SETTINGS)).unwrap(), oversized);
}

#[test]
fn a_checked_settings_handle_blocks_in_place_edits_and_replacement() {
    let fixture = Fixture::new();
    let directory = fixture.directory();
    let path = fixture.path().join(SETTINGS);
    let first = directory
        .save_settings(SettingsStamp::Missing, b"saved")
        .unwrap();

    let checked = directory.check_settings(first).unwrap();
    assert_eq!(checked.contents().unwrap(), Some(b"saved".as_slice()));
    assert!(fs::write(&path, b"other").is_err());
    assert!(fs::remove_file(&path).is_err());
    assert!(directory.save_settings(first, b"other").is_err());
    assert_eq!(fs::read(&path).unwrap(), b"saved");
    drop(checked);

    fs::write(&path, b"other").unwrap();
    assert!(directory.check_settings(first).is_err());
    assert!(directory.save_settings(first, b"stale").is_err());
    assert!(
        directory
            .save_settings(SettingsStamp::Missing, b"stale")
            .is_err()
    );
    assert_eq!(fs::read(&path).unwrap(), b"other");
    assert_eq!(fs::read_dir(fixture.path()).unwrap().count(), 2);
}

#[test]
fn same_length_edits_during_flush_and_identical_replacements_retire_the_stamp() {
    let fixture = Fixture::new();
    let directory = fixture.directory();
    let root = fixture.path();
    let original = directory
        .save_settings(SettingsStamp::Missing, b"first")
        .unwrap();
    let result = files::publish(
        &root,
        SETTINGS,
        || directory.replacement(original),
        |file| {
            file.write_all(b"stale")?;
            fs::write(root.join(SETTINGS), b"other")
        },
    );
    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::AlreadyExists);
    assert_eq!(fs::read(root.join(SETTINGS)).unwrap(), b"other");

    let current = directory.settings().unwrap().stamp;
    let replacement = directory.save_settings(current, b"other").unwrap();
    assert!(current != replacement);
    assert!(directory.save_settings(current, b"stale").is_err());
    assert_eq!(fs::read(root.join(SETTINGS)).unwrap(), b"other");
    assert_eq!(fs::read_dir(root).unwrap().count(), 2);
}

#[test]
fn oversized_recovery_is_bounded_and_specific_to_one_file() {
    let fixture = Fixture::new();
    let directory = fixture.directory();
    let path = fixture.path().join(SETTINGS);
    let size = SETTINGS_LIMIT as u64 + 1;
    File::create(&path).unwrap().set_len(size).unwrap();
    let stamp = directory.settings().unwrap().stamp;
    assert!(matches!(stamp, SettingsStamp::Oversized(_, len, _) if len == size));

    File::create(&path).unwrap().set_len(size * 2).unwrap();
    assert!(directory.save_settings(stamp, b"defaults").is_err());
    assert_eq!(fs::metadata(&path).unwrap().len(), size * 2);
    let reviewed = directory.settings().unwrap().stamp;
    directory.save_settings(reviewed, b"defaults").unwrap();
    assert_eq!(fs::read(path).unwrap(), b"defaults");
}

#[test]
fn failed_write_or_racing_first_create_preserves_original_and_removes_only_its_temp() {
    let fixture = Fixture::new();
    let directory = fixture.directory();
    let root = fixture.path();
    directory.write_settings(b"first").unwrap();
    fs::write(root.join("other.tmp"), b"keep").unwrap();

    let stamp = directory.settings().unwrap().stamp;
    let failed: io::Result<()> = files::publish(
        &root,
        SETTINGS,
        || directory.replacement(stamp),
        |file| {
            file.write_all(b"partial")?;
            Err(io::ErrorKind::StorageFull.into())
        },
    );
    let race = files::publish(
        &root,
        SETTINGS,
        || Ok(None),
        |file| file.write_all(b"racing"),
    );

    assert!(failed.is_err());
    assert!(race.is_err());
    assert_eq!(directory.read_settings().unwrap().unwrap(), b"first");
    assert_eq!(fs::read(root.join("other.tmp")).unwrap(), b"keep");
    assert_eq!(fs::read_dir(&root).unwrap().count(), 3);
}

#[test]
fn protected_key_round_trips_and_rejects_replaced_or_corrupt_ciphertext() {
    let fixture = Fixture::new();
    let directory = fixture.directory();
    let path = fixture.path().join(INDEX_KEY);
    assert!(!path.exists());

    let key = directory.index_key().unwrap();
    let sealed = fs::read(&path).unwrap();
    assert!(!sealed.windows(key.len()).any(|window| window == key));
    drop(directory);

    let directory = fixture.directory();
    assert!(directory.index_key().unwrap() == key);
    fs::rename(&path, fixture.path().join("previous")).unwrap();
    fs::write(&path, &sealed).unwrap();
    assert!(directory.index_key().is_err());

    fs::write(&path, b"broken").unwrap();
    assert!(directory.index_key().is_err());
    assert_eq!(fs::read(&path).unwrap(), b"broken");
}

#[test]
fn never_generates_a_key_when_any_database_file_survives() {
    let fixture = Fixture::new();
    let directory = fixture.directory();

    for name in [DATABASE].into_iter().chain(SIDECARS) {
        let path = fixture.path().join(name);
        fs::write(&path, b"existing").unwrap();

        assert!(directory.index_key().is_err());
        assert!(!fixture.path().join(INDEX_KEY).exists());
        assert_eq!(directory.database().is_ok(), name == DATABASE);
        fs::remove_file(path).unwrap();
    }
}

#[test]
fn cleanup_is_exclusive_repeatable_and_keeps_settings_and_unrelated_files() {
    let fixture = Fixture::new();
    let directory = fixture.directory();
    let root = fixture.path();
    let original = directory.index_key().unwrap();
    directory.write_settings(b"keep").unwrap();
    let names = [DATABASE].into_iter().chain(SIDECARS);
    for name in names.clone().chain(["usage.sqlite3.extra"]) {
        fs::write(root.join(name), b"existing").unwrap();
    }

    let path = directory.database().unwrap();
    let busy = File::open(path).unwrap();
    assert!(
        directory
            .index_files()
            .and_then(IndexFiles::remove)
            .is_err()
    );
    assert!(names.clone().all(|name| root.join(name).exists()));
    assert!(root.join(INDEX_KEY).exists());
    drop(busy);

    directory
        .index_files()
        .and_then(IndexFiles::remove)
        .unwrap();
    directory
        .index_files()
        .and_then(IndexFiles::remove)
        .unwrap();
    assert!(
        names
            .chain([INDEX_KEY])
            .all(|name| !root.join(name).exists())
    );
    assert_eq!(directory.read_settings().unwrap().unwrap(), b"keep");
    assert_eq!(
        fs::read(root.join("usage.sqlite3.extra")).unwrap(),
        b"existing"
    );
    assert!(directory.index_key().unwrap() != original);
}

#[test]
fn refuses_hard_links_without_touching_the_target_or_other_index_files() {
    let fixture = Fixture::new();
    let directory = fixture.directory();
    let root = fixture.path();
    let target = root.join("other");
    fs::write(&target, b"keep").unwrap();

    fs::hard_link(&target, root.join(SETTINGS)).unwrap();
    assert!(directory.read_settings().is_err());
    assert!(directory.write_settings(b"new").is_err());

    let key = directory.index_key().unwrap();
    for name in [DATABASE].into_iter().chain(SIDECARS) {
        let path = root.join(name);
        fs::hard_link(&target, &path).unwrap();

        assert!(directory.database().is_err());
        assert!(
            directory
                .index_files()
                .and_then(IndexFiles::remove)
                .is_err()
        );
        assert!(directory.index_key().unwrap() == key);
        fs::remove_file(&path).unwrap();
    }

    assert_eq!(fs::read(target).unwrap(), b"keep");
}

#[test]
fn consent_identity_changes_on_rename_or_directory_replacement() {
    let fixture = Fixture::new();
    let path = fixture.path();
    let moved = fixture.0.join("moved");
    fs::create_dir(&path).unwrap();

    let original = scope_id(&path).unwrap();
    assert_eq!(scope_id(&path).unwrap(), original);
    assert_eq!(scope_id(&fixture.0.join("PRIVATE")).unwrap(), original);

    fs::rename(&path, &moved).unwrap();
    fs::create_dir(&path).unwrap();
    assert_ne!(scope_id(&moved).unwrap(), original);
    assert_ne!(scope_id(&path).unwrap(), original);
}
// An NTFS junction is a real redirected directory and requires no developer
// mode or symbolic link privilege. Both paths live inside the disposable fixture.
fn junction(target: &Path, link: &Path) {
    use std::os::windows::ffi::OsStrExt;

    use windows::Win32::System::IO::DeviceIoControl;
    use windows::Win32::System::Ioctl::FSCTL_SET_REPARSE_POINT;
    use windows::Win32::System::SystemServices::IO_REPARSE_TAG_MOUNT_POINT;

    let print: Vec<_> = target.as_os_str().encode_wide().collect();
    let substitute: Vec<_> = r"\??\"
        .encode_utf16()
        .chain(print.iter().copied())
        .collect();
    let sub_bytes = u16::try_from(size_of_val(&substitute[..])).unwrap();
    let print_bytes = u16::try_from(size_of_val(&print[..])).unwrap();

    // REPARSE_DATA_BUFFER with mount-point offsets measured in bytes.
    let mut buffer = IO_REPARSE_TAG_MOUNT_POINT.to_le_bytes().to_vec();
    for field in [
        12 + sub_bytes + print_bytes,
        0,
        0,
        sub_bytes,
        sub_bytes + 2,
        print_bytes,
    ] {
        buffer.extend(field.to_le_bytes());
    }
    for unit in substitute.into_iter().chain([0]).chain(print).chain([0]) {
        buffer.extend(unit.to_le_bytes());
    }

    fs::create_dir(link).unwrap();
    let file = OpenOptions::new()
        .write(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0 | FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(link)
        .unwrap();

    // SAFETY: The newly created empty directory and mount-point buffer stay
    // alive throughout this synchronous request, which takes no output buffer.
    unsafe {
        DeviceIoControl(
            files::handle(&file),
            FSCTL_SET_REPARSE_POINT,
            Some(buffer.as_ptr().cast()),
            buffer.len() as u32,
            None,
            0,
            Some(&mut 0),
            None,
        )
        .unwrap();
    }
}

#[test]
fn rejects_redirected_roots_ancestors_and_files() {
    let fixture = Fixture::new();
    let directory = fixture.directory();
    let target = fixture.0.join("real");
    fs::create_dir(&target).unwrap();
    fs::create_dir(target.join("child")).unwrap();
    fs::write(target.join("data"), b"keep").unwrap();
    let link = fixture.0.join("redirect");
    junction(&target, &link);
    junction(&target, &fixture.path().join(SETTINGS));
    junction(&target, &fixture.path().join(DATABASE));
    assert_eq!(fs::read(link.join("data")).unwrap(), b"keep");

    assert!(scope_id(&link).is_err());
    assert!(scope_id(&link.join("child")).is_err());
    assert!(Instance::at(&link).is_err());
    assert!(Instance::at(&link.join("new")).is_err());
    assert!(directory.read_settings().is_err());
    assert!(directory.write_settings(b"new").is_err());
    assert!(directory.database().is_err());
    assert!(
        directory
            .index_files()
            .and_then(IndexFiles::remove)
            .is_err()
    );
    assert_eq!(fs::read(target.join("data")).unwrap(), b"keep");
    assert!(!target.join("new").exists());
}

#[test]
fn rejects_a_different_destination_even_if_it_has_private_permissions() {
    let fixture = Fixture::new();
    let directory = fixture.directory();
    let root = fixture.path();
    directory.write_settings(b"first").unwrap();

    let stamp = directory.settings().unwrap().stamp;
    let result = files::publish(
        &root,
        SETTINGS,
        || directory.replacement(stamp),
        |file| {
            file.write_all(b"new")?;
            fs::rename(root.join(SETTINGS), root.join("moved"))?;
            fs::write(root.join(SETTINGS), b"other")
        },
    );

    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::AlreadyExists);
    assert_eq!(directory.read_settings().unwrap().unwrap(), b"other");
    assert_eq!(fs::read(root.join("moved")).unwrap(), b"first");
    assert_eq!(fs::read_dir(root).unwrap().count(), 3);
}

#[test]
fn abrupt_exit_during_publication() {
    const CHILD: &str = "WINPROMPT_TEST_CRASH_ROOT";
    if let Some(path) = std::env::var_os(CHILD) {
        let path = PathBuf::from(path);
        assert!(path.starts_with(std::env::temp_dir()));
        assert_eq!(path.file_name().unwrap(), "private");
        let directory = Instance::at(&path).unwrap().unwrap().directory();
        let stamp = directory.settings().unwrap().stamp;
        let _: io::Result<()> = files::publish(
            &path,
            SETTINGS,
            || directory.replacement(stamp),
            |file| {
                file.write_all(b"partial-synthetic")?;
                file.sync_all()?;
                std::process::exit(19);
            },
        );
        panic!("child publication did not run");
    }

    let fixture = Fixture::new();
    fixture.directory().write_settings(b"first").unwrap();
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .env(CHILD, fixture.path())
        .args([
            "--exact",
            "platform::local::tests::abrupt_exit_during_publication",
        ])
        .status()
        .unwrap();

    assert_eq!(status.code(), Some(19));
    assert_eq!(fs::read_dir(fixture.path()).unwrap().count(), 2);
    assert_eq!(
        fixture.directory().read_settings().unwrap().unwrap(),
        b"first"
    );
}

#[test]
fn settings_follow_long_unicode_profiles() {
    let fixture = Fixture::new();
    let path = fixture.0.join("漢Ж".repeat(90)).join("Δ".repeat(48));
    fs::create_dir_all(&path).unwrap();

    let id = scope_id(&path).unwrap();
    let directory = Instance::at(&path.join("private"))
        .unwrap()
        .unwrap()
        .directory();
    directory.write_settings(b"first").unwrap();
    directory.write_settings(b"second").unwrap();
    let key = directory.index_key().unwrap();

    assert_eq!(scope_id(&path).unwrap(), id);
    assert_eq!(directory.read_settings().unwrap().unwrap(), b"second");
    assert!(directory.index_key().unwrap() == key);
    directory
        .index_files()
        .and_then(IndexFiles::remove)
        .unwrap();
}

#[test]
fn multiple_simultaneous_first_key_attempts() {
    use std::{sync::Barrier, thread};

    let fixture = Fixture::new();
    let directory = fixture.directory();
    for _ in 0..5 {
        let gate = Barrier::new(8);
        let attempts = thread::scope(|scope| {
            let tasks: Vec<_> = (0..8)
                .map(|_| {
                    scope.spawn(|| {
                        gate.wait();
                        directory.index_key()
                    })
                })
                .collect();
            tasks
                .into_iter()
                .map(|task| task.join().unwrap())
                .collect::<Vec<_>>()
        });

        let actual = directory.index_key().unwrap();
        assert!(attempts.iter().any(|a| a.is_ok()));
        assert!(attempts.into_iter().flatten().all(|key| key == actual));
        assert_eq!(fs::read_dir(fixture.path()).unwrap().count(), 2);
        directory
            .index_files()
            .and_then(IndexFiles::remove)
            .unwrap();
    }
}

#[test]
fn a_new_sidecar_invalidates_previously_inspected_files() {
    let fixture = Fixture::new();
    let directory = fixture.directory();
    let root = fixture.path();
    let key = directory.index_key().unwrap();
    let path = root.join(DATABASE);
    fs::write(&path, b"preserve").unwrap();

    let preview = directory.index_files().unwrap();
    assert!(fs::write(&path, b"replaced").is_err());
    assert!(fs::rename(&path, root.join("moved")).is_err());
    fs::write(root.join(SIDECARS[0]), b"new").unwrap();

    assert!(preview.remove().is_err());
    assert_eq!(fs::read(path).unwrap(), b"preserve");
    assert_eq!(fs::read(root.join(SIDECARS[0])).unwrap(), b"new");
    assert!(directory.index_key().unwrap() == key);
}

#[test]
fn read_only_quarantine_leaves_the_entire_set_intact() {
    let fixture = Fixture::new();
    let directory = fixture.directory();
    let root = fixture.path();
    let key = directory.index_key().unwrap();
    let archive = root.join(QUARANTINE);
    fs::write(&archive, b"archive").unwrap();
    fs::write(root.join(SIDECARS[0]), b"journal").unwrap();
    let original = archive.metadata().unwrap().permissions();
    let mut read_only = original.clone();
    read_only.set_readonly(true);
    fs::set_permissions(&archive, read_only).unwrap();

    let result = directory.quarantine_files().unwrap().remove();
    fs::set_permissions(&archive, original).unwrap();

    assert!(result.is_err());
    assert_eq!(fs::read(archive).unwrap(), b"archive");
    assert_eq!(fs::read(root.join(SIDECARS[0])).unwrap(), b"journal");
    assert!(directory.index_key().unwrap() == key);
}
