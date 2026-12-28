//! Installed Codex app-server protocol. Each session verifies the required methods.
#![forbid(unsafe_code)]

mod login;
mod normalize;
mod session;
mod transport;
mod wire;

use semver::Version;

pub(crate) use session::read;
pub(crate) use transport::{Budget, Pipes, Transport};

/// Try the 0.180 protocol on later stable 0.x builds. A new major needs review.
pub(crate) fn supports_cli(line: &[u8]) -> bool {
    let Some(number) = line.strip_prefix(b"codex-cli ") else {
        return false;
    };
    let Ok(text) = str::from_utf8(number) else {
        return false;
    };
    let Ok(version) = Version::parse(text) else {
        return false;
    };

    version.major == 0 && version.minor >= 180 && version.pre.is_empty()
}

#[cfg(test)]
mod tests;
