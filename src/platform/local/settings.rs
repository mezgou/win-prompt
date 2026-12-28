//! Tie every settings mutation to the private file that supplied the user's choices.

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::os::windows::fs::OpenOptionsExt;

use windows::Win32::Storage::FileSystem::{
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_FLAG_OVERLAPPED,
    FILE_SHARE_READ, FILE_SHARE_WRITE,
};

use super::{Directory, SETTINGS, SETTINGS_LIMIT, check_entry, files, permissions};

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum SettingsStamp {
    Missing,
    Present(files::FileId, blake3::Hash),
    Oversized(files::FileId, u64, i64),
}

/// Hold an existing file against edits and renames while checking a decision.
/// The worker retains only the stamp between operations, even for an invalid file.
pub(crate) struct SettingsFile {
    pub(crate) stamp: SettingsStamp,
    bytes: Option<Vec<u8>>,
    file: Option<File>,
}

impl SettingsFile {
    pub(crate) fn contents(&self) -> io::Result<Option<&[u8]>> {
        if matches!(self.stamp, SettingsStamp::Oversized(..)) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(self.bytes.as_deref())
    }
}

impl Directory {
    pub(crate) fn settings(&self) -> io::Result<SettingsFile> {
        let Some(file) = files::open(&self.root()?.join(SETTINGS))? else {
            return Ok(SettingsFile {
                stamp: SettingsStamp::Missing,
                bytes: None,
                file: None,
            });
        };

        let id = files::identity(&file)?;
        let len = file.metadata()?.len();
        let (stamp, bytes) = if len > SETTINGS_LIMIT as u64 {
            let change = files::change_time(&file)?;
            (SettingsStamp::Oversized(id, len, change), None)
        } else {
            let data = files::read(&file, SETTINGS_LIMIT)?;
            (SettingsStamp::Present(id, blake3::hash(&data)), Some(data))
        };

        Ok(SettingsFile {
            stamp,
            bytes,
            file: Some(file),
        })
    }

    pub(crate) fn check_settings(&self, expected: SettingsStamp) -> io::Result<SettingsFile> {
        let current = self.settings()?;
        if current.stamp != expected {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        Ok(current)
    }

    pub(crate) fn save_settings(
        &self,
        expected: SettingsStamp,
        data: &[u8],
    ) -> io::Result<SettingsStamp> {
        if data.len() > SETTINGS_LIMIT {
            return Err(io::ErrorKind::InvalidInput.into());
        }

        files::publish(
            self.root()?,
            SETTINGS,
            || self.replacement(expected),
            |file| {
                file.write_all(data)?;
                let id = files::identity(file)?;
                Ok(SettingsStamp::Present(id, blake3::hash(data)))
            },
        )
    }

    pub(super) fn replacement(&self, expected: SettingsStamp) -> io::Result<Option<File>> {
        Ok(self.check_settings(expected)?.file)
    }

    pub(crate) fn settings_directory(&self) -> io::Result<File> {
        let file = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0)
            .custom_flags(
                FILE_FLAG_BACKUP_SEMANTICS.0
                    | FILE_FLAG_OPEN_REPARSE_POINT.0
                    | FILE_FLAG_OVERLAPPED.0,
            )
            .open(self.root()?)?;
        check_entry(&file, true)?;
        if files::identity(&file)? != self.0.id {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        permissions::verify(&file)?;
        Ok(file)
    }

    #[cfg(test)]
    pub(crate) fn settings_path(&self) -> std::path::PathBuf {
        self.0.path.join(SETTINGS)
    }

    #[cfg(test)]
    pub(crate) fn read_settings(&self) -> io::Result<Option<Vec<u8>>> {
        let settings = self.settings()?;
        settings.contents()?;
        Ok(settings.bytes)
    }

    #[cfg(test)]
    pub(crate) fn write_settings(&self, data: &[u8]) -> io::Result<()> {
        let stamp = self.settings()?.stamp;
        self.save_settings(stamp, data).map(drop)
    }
}
