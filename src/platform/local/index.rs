//! Pin the exact private files that were inspected before approving deletion.

use std::fs::{File, symlink_metadata};
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use super::{DATABASE, Directory, INDEX_KEY, QUARANTINE, SIDECARS, files};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct IndexStamp {
    id: files::FileId,
    changed: i64,
    length: u64,
    pub(crate) modified: SystemTime,
}

struct Entry {
    name: &'static str,
    stamp: IndexStamp,
    file: File,
}

#[derive(Clone, Copy)]
enum Selection {
    All,
    Archive,
}

pub(crate) struct IndexFiles {
    directory: Directory,
    selection: Selection,
    entries: Vec<Entry>,
}

impl Directory {
    /// Read the fixed list of private index names without creating files or decrypting the key.
    pub(crate) fn index_files(&self) -> io::Result<IndexFiles> {
        IndexFiles::open(self, Selection::All, files::open)
    }

    /// The key and SQLite sidecars belong to the live database whenever it exists.
    /// Its owner may have a write handle open while an older quarantine expires.
    pub(crate) fn quarantine_files(&self) -> io::Result<IndexFiles> {
        let root = self.root()?;
        if !exists(&root.join(QUARANTINE))? || exists(&root.join(DATABASE))? {
            return IndexFiles::open(self, Selection::Archive, files::open);
        }

        let files = self.index_files()?;
        if files.entries.iter().any(|entry| entry.name == DATABASE) {
            return Err(io::ErrorKind::AlreadyExists.into());
        }

        Ok(files)
    }
}

fn exists(path: &Path) -> io::Result<bool> {
    match symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

impl IndexFiles {
    fn open(
        directory: &Directory,
        selection: Selection,
        access: fn(&Path) -> io::Result<Option<File>>,
    ) -> io::Result<Self> {
        let root = directory.root()?;
        let mut entries = Vec::new();
        let names = SIDECARS
            .into_iter()
            .chain([DATABASE, QUARANTINE, INDEX_KEY]);

        for name in names {
            if matches!(selection, Selection::Archive) && name != QUARANTINE {
                continue;
            }
            let Some(file) = access(&root.join(name))? else {
                continue;
            };

            let metadata = file.metadata()?;
            let stamp = IndexStamp {
                id: files::identity(&file)?,
                changed: files::change_time(&file)?,
                length: metadata.len(),
                modified: metadata.modified()?,
            };
            entries.push(Entry { name, stamp, file });
        }

        Ok(Self {
            directory: directory.clone(),
            selection,
            entries,
        })
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Do not start a fresh index alongside an orphaned sidecar or quarantine.
    pub(crate) fn database_path(&self) -> Option<PathBuf> {
        if !matches!(self.selection, Selection::All) {
            return None;
        }
        if self.entries.iter().all(|e| e.name != DATABASE)
            && self.entries.iter().any(|e| e.name != INDEX_KEY)
        {
            return None;
        }

        Some(self.directory.0.path.join(DATABASE))
    }

    pub(crate) fn archive(&self) -> Option<IndexStamp> {
        self.entries
            .iter()
            .find(|e| e.name == QUARANTINE)
            .map(|e| e.stamp)
    }

    pub(crate) fn databases(&self) -> impl Iterator<Item = (PathBuf, &File)> {
        self.entries
            .iter()
            .filter(|e| matches!(e.name, DATABASE | QUARANTINE))
            .map(|e| (self.directory.0.path.join(e.name), &e.file))
    }

    pub(crate) fn wal(&self) -> Option<&File> {
        self.entries
            .iter()
            .find(|e| e.name == SIDECARS[1])
            .map(|e| &e.file)
    }

    /// Reopen the entire selection exclusively and compare identities before removing
    /// any file. This also rejects new entries that appeared after the schema check.
    pub(crate) fn remove(self) -> io::Result<()> {
        let expected: Vec<_> = self
            .entries
            .into_iter()
            .map(|entry| (entry.name, entry.stamp))
            .collect();
        let exclusive = Self::open(&self.directory, self.selection, files::exclusive)?;
        let current = exclusive.entries.iter().map(|e| (e.name, e.stamp));
        if current.ne(expected) {
            return Err(io::ErrorKind::AlreadyExists.into());
        }

        files::remove(exclusive.entries.into_iter().map(|e| e.file).collect())
    }
}
