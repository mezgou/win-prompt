//! Resolve the desktop installation without searching PATH or invoking a shell.

mod browser;
mod job;
mod trust;

use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;

use windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_TRAVERSE,
};
use windows::Win32::UI::Shell::{
    FOLDERID_LocalAppData, FOLDERID_Profile, FOLDERID_RoamingAppData, FOLDERID_System,
    FOLDERID_Windows,
};

use super::local::{check_entry, known_folder, require_local};
pub(crate) use browser::open_browser;
#[cfg(test)]
pub(crate) use job::resources;
pub(crate) use job::{Launch, Process};
pub(crate) use trust::Stamp;

pub(crate) fn installed_cli() -> Option<PathBuf> {
    let path = installation_path().ok()?;
    let physical = resolve(&path).ok()?;
    let metadata = physical.symlink_metadata().ok()?;

    (metadata.is_file() && metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0)
        .then_some(path)
}

fn installation_path() -> io::Result<PathBuf> {
    Ok(known_folder(&FOLDERID_LocalAppData)?.join(r"Programs\OpenAI\Codex\bin\codex.exe"))
}

fn resolve(path: &Path) -> io::Result<PathBuf> {
    if path != installation_path()? {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let bin = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    require_local(bin)?;
    if bin.symlink_metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0 {
        return Ok(path.to_owned());
    }

    // Codex Desktop uses two junctions. Inspect both link targets without following
    // either through a shell or accepting arbitrary redirects into the profile.
    let package = known_folder(&FOLDERID_Profile)?.join(r".codex\packages\standalone");
    let current = package.join("current");
    if target(bin)? != current.join("bin") {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    require_local(&current)?;
    let release = target(&current)?;
    let physical = release_image(&package, &release)?;
    require_local(&physical)?;
    Ok(physical)
}

fn target(link: &Path) -> io::Result<PathBuf> {
    let target = std::fs::read_link(link)?;
    let path = target.to_str().ok_or(io::ErrorKind::InvalidData)?;
    Ok(PathBuf::from(path.strip_prefix(r"\\?\").unwrap_or(path)))
}

fn release_image(package: &Path, release: &Path) -> io::Result<PathBuf> {
    let name = release
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    if release.parent() != Some(&package.join("releases"))
        || !name.ends_with("-x86_64-pc-windows-msvc")
        || !name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b'_'))
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(release.join(r"bin\codex.exe"))
}

/// Hold a local directory and its ancestors against replacement until this operation ends.
pub(crate) fn hold_directory(path: &Path) -> io::Result<Vec<File>> {
    require_local(path)?;
    let directories: Vec<_> = path
        .ancestors()
        .filter(|dir| dir.parent().is_some())
        .collect();
    let mut handles = Vec::with_capacity(directories.len());
    for dir in directories.into_iter().rev() {
        // Attribute-only handles do not participate in Windows share checks.
        // Traversal pins each name without requiring directory enumeration.
        let handle = OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES.0 | FILE_TRAVERSE.0)
            .share_mode(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0 | FILE_FLAG_OPEN_REPARSE_POINT.0)
            .open(dir)?;
        check_entry(&handle, true)?;
        handles.push(handle);
    }

    let current = handles.last().ok_or(io::ErrorKind::InvalidInput)?;
    trust::check_path(current, path)?;
    Ok(handles)
}

pub(crate) enum Invocation {
    Version,
    AppServer,
}

impl Invocation {
    fn apply(self, command: &mut Command) {
        match self {
            Self::Version => command.arg("--version"),
            Self::AppServer => command.args(["app-server", "--listen", "stdio://"]),
        };
    }
}

pub(crate) struct Cli {
    path: PathBuf,
    stamp: Stamp,
    _image: File,
    _parents: Vec<File>,
}

impl Cli {
    /// Hold every ancestor against renames and deny image modification or replacement
    /// between the publisher check, version probe and suspended process creation.
    pub(crate) fn open(path: &Path) -> io::Result<Self> {
        let resolved = resolve(path)?;
        let path = resolved.as_path();

        let parents = hold_directory(path.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
        let image = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ.0)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
            .open(path)?;
        check_entry(&image, false)?;
        trust::check_path(&image, path)?;
        let stamp = trust::stamp(&image)?;
        if !trust::signed_by_openai(&image, path) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }

        Ok(Self {
            path: path.to_owned(),
            stamp,
            _image: image,
            _parents: parents,
        })
    }

    pub(crate) fn stamp(&self) -> Stamp {
        self.stamp
    }

    pub(crate) fn spawn(&self, home: &Path, invocation: Invocation) -> io::Result<Launch> {
        let mut command = neutral_command(&self.path, home)?;
        invocation.apply(&mut command);
        job::spawn(command)
    }
}

fn neutral_command(path: &Path, home: &Path) -> io::Result<Command> {
    configure(
        Command::new(path),
        home,
        &known_folder(&FOLDERID_Profile)?,
        &known_folder(&FOLDERID_LocalAppData)?,
        &known_folder(&FOLDERID_RoamingAppData)?,
    )
}

fn configure(
    mut command: Command,
    home: &Path,
    profile: &Path,
    local: &Path,
    roaming: &Path,
) -> io::Result<Command> {
    if !Path::new(command.get_program()).is_absolute()
        || !home.is_absolute()
        || home.to_str().is_none()
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }

    let windows = known_folder(&FOLDERID_Windows)?;
    let system = known_folder(&FOLDERID_System)?;
    let temp = local.join("Temp");
    command
        .current_dir(&system)
        .env_clear()
        .env("SystemRoot", &windows)
        .env("windir", &windows)
        .env("PATH", &system)
        .env("USERPROFILE", profile)
        .env("LOCALAPPDATA", local)
        .env("APPDATA", roaming)
        .env("TEMP", &temp)
        .env("TMP", temp)
        .env("CODEX_HOME", home);
    Ok(command)
}

#[cfg(test)]
pub(crate) fn fixture_command(path: &Path, home: &Path) -> io::Result<Command> {
    let root = home.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let profile = root.join("profile");
    let parent = root.join("parent");

    // Exercise the same allowlist against fabricated ambient data. The job
    // launcher must also replace the preconfigured file with a private pipe.
    let mut command = Command::new(path);
    command
        .current_dir(&parent)
        .env("USERPROFILE", &parent)
        .env("HOME", &parent)
        .env("PATH", &parent)
        .env("CODEX_HOME", parent.join(".codex"))
        .env("CODEX_PLUGIN_PATH", parent.join(".agents"))
        .env("OPENAI_API_KEY", "synthetic-only")
        .env("CODEX_API_KEY", "synthetic-only")
        .env("CODEX_AUTH_ISSUER", "https://example.invalid")
        .env("RUST_LOG", "trace")
        .stdin(File::open(parent.join("input"))?);

    configure(
        command,
        home,
        &profile,
        &profile.join(r"AppData\Local"),
        &profile.join(r"AppData\Roaming"),
    )
}

#[cfg(test)]
pub(crate) fn fixture(path: &Path, home: &Path, scenario: &str) -> io::Result<Launch> {
    let mut command = fixture_command(path, home)?;
    match scenario {
        "burst" => Invocation::AppServer.apply(&mut command),
        "version" => Invocation::Version.apply(&mut command),
        _ => {
            command.arg(scenario);
        }
    }
    job::spawn(command)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directory_lease_blocks_replacement_until_the_burst_ends() {
        let root = std::env::temp_dir().join(format!("WinPrompt-lease-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let _cleanup = std::mem::DropGuard::new(&root, |root| {
            let _ = std::fs::remove_dir_all(root);
        });
        let parent = root.join("parent");
        let home = parent.join("home");
        std::fs::create_dir_all(&home).unwrap();

        let guard = hold_directory(&home).unwrap();
        assert!(std::fs::rename(&home, parent.join("other")).is_err());
        assert!(std::fs::rename(&parent, root.join("moved")).is_err());

        drop(guard);
        std::fs::rename(&home, parent.join("other")).unwrap();
        std::fs::rename(&parent, root.join("moved")).unwrap();
    }

    #[test]
    fn only_a_direct_named_release_is_eligible_for_signature_validation() {
        let root = Path::new(r"C:\Synthetic\standalone");
        let name = "0.180.0-x86_64-pc-windows-msvc";
        let release = root.join("releases").join(name);

        let resolved = release_image(root, &release).unwrap();

        assert_eq!(resolved, release.join(r"bin\codex.exe"));
        for other in [
            root.join(name),
            release.join(name),
            root.join("releases").join("..").join(name),
            root.join("releases").join("codex.cmd"),
            Path::new(r"\\server\share\releases").join(name),
        ] {
            assert!(release_image(root, &other).is_err());
        }
    }

    #[test]
    fn untrusted_executable_and_home_forms_are_rejected_without_path_search() {
        let path = Path::new(r"C:\Synthetic\codex.exe");
        for bad in [
            "codex.exe",
            "codex.cmd",
            "codex.ps1",
            r".\codex",
            r"\\host\data\app",
        ] {
            assert!(resolve(Path::new(bad)).is_err());
            assert!(hold_directory(Path::new(bad)).is_err());
        }
        assert!(neutral_command(path, Path::new("relative")).is_err());
    }
}
