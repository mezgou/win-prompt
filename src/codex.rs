//! Installed Codex app-server protocol, pinned to the tested CLI profile.
#![forbid(unsafe_code)]

mod login;
mod normalize;
mod session;
mod transport;
mod wire;

pub(crate) use session::read;
pub(crate) use transport::{Budget, Pipes, Transport};

pub(crate) const VERSION: &[u8] = b"codex-cli 0.180.0";

#[cfg(test)]
mod tests;
