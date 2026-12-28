//! Per-test disposable roots. Never point a fixture at installed Codex data.

use std::fs;
use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

pub(crate) struct Fixture(pub(crate) PathBuf);

impl Fixture {
    /// Restrict subprocess tests to a disposable history root in the temp directory.
    pub(crate) fn child_root() -> PathBuf {
        let root = std::env::current_dir().unwrap().canonicalize().unwrap();
        let base = std::env::temp_dir().canonicalize().unwrap();
        assert_eq!(root.parent(), Some(base.as_path()));
        assert!(
            root.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("winprompt-history-")
        );
        root
    }

    pub(crate) fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);

        let base = std::env::temp_dir().canonicalize().unwrap();
        loop {
            let number = NEXT.fetch_add(1, Ordering::Relaxed);
            let name = format!("winprompt-history-{}-{number}", std::process::id());
            let path = base.join(name);

            match fs::create_dir(&path) {
                Ok(()) => return Self(path),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => panic!("test directory creation failed: {:?}", error.kind()),
            }
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let base = std::env::temp_dir().canonicalize().unwrap();
        assert_eq!(self.0.parent(), Some(base.as_path()));
        assert_eq!(self.0.canonicalize().unwrap(), self.0);
        fs::remove_dir_all(&self.0).unwrap();
    }
}
