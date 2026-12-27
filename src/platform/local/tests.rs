use std::fs;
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
fn failed_write_or_racing_first_create_preserves_original_and_removes_only_its_temp() {
    let fixture = Fixture::new();
    let directory = fixture.directory();
    let root = fixture.path();
    directory.write_settings(b"first").unwrap();
    fs::write(root.join("other.tmp"), b"keep").unwrap();

    let failed: io::Result<()> = files::publish(&root, SETTINGS, true, |file| {
        file.write_all(b"partial")?;
        Err(io::ErrorKind::StorageFull.into())
    });
    let race = files::publish(&root, SETTINGS, false, |file| file.write_all(b"racing"));

    assert!(failed.is_err());
    assert!(race.is_err());
    assert_eq!(directory.read_settings().unwrap().unwrap(), b"first");
    assert_eq!(fs::read(root.join("other.tmp")).unwrap(), b"keep");
    assert_eq!(fs::read_dir(&root).unwrap().count(), 3);
}

#[test]
fn rejects_a_different_destination_even_if_it_has_private_permissions() {
    let fixture = Fixture::new();
    let directory = fixture.directory();
    let root = fixture.path();
    directory.write_settings(b"first").unwrap();

    let result = files::publish(&root, SETTINGS, true, |file| {
        file.write_all(b"new")?;
        fs::rename(root.join(SETTINGS), root.join("moved"))?;
        fs::write(root.join(SETTINGS), b"other")
    });

    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::AlreadyExists);
    assert_eq!(directory.read_settings().unwrap().unwrap(), b"other");
    assert_eq!(fs::read(root.join("moved")).unwrap(), b"first");
    assert_eq!(fs::read_dir(root).unwrap().count(), 3);
}
