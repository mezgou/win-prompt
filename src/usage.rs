#![forbid(unsafe_code)]

pub(crate) mod catalog;
pub(crate) mod discover;
mod normalize;
pub(crate) mod reader;

use crate::domain::usage::Digest;

/// Only the local worker holds this capability. No key or raw identifier leaves it.
pub(crate) struct Keys {
    scope: Digest,
}

impl Keys {
    pub(crate) fn new(key: Digest, root_id: &[u8; 24], path: &[u8]) -> Self {
        let mut state = blake3::Hasher::new_keyed(&key);
        state.update(b"WinPrompt.scope.v1\0");
        state.update(root_id);
        state.update(path);

        Self {
            scope: state.finalize().into(),
        }
    }

    pub(crate) fn scope_id(&self) -> Digest {
        self.digest(b"index", &[])
    }

    pub(crate) fn source(&self, id: &[u8; 24]) -> Digest {
        self.digest(b"source", id)
    }

    pub(crate) fn boundary(&self, bytes: &[u8]) -> Digest {
        self.digest(b"checkpoint", bytes)
    }

    fn response(&self, id: &str) -> Digest {
        self.digest(b"response", id.as_bytes())
    }

    /// Opaque markers let a future catalog recognize new models without storing provider strings.
    fn model(&self, model: &str) -> Digest {
        self.digest(b"model", model.as_bytes())
    }

    fn digest(&self, domain: &[u8], value: &[u8]) -> Digest {
        let mut state = blake3::Hasher::new_keyed(&self.scope);
        state.update(domain);
        state.update(&[0]);
        state.update(value);

        state.finalize().into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifiers_depend_on_scope_key_and_domain() {
        let keys = Keys::new([1; 32], &[1; 24], b"scope");
        let other_scope = Keys::new([1; 32], &[2; 24], b"scope");
        let new_key = Keys::new([2; 32], &[1; 24], b"scope");

        let id = keys.response("fixture");

        assert_ne!(id, other_scope.response("fixture"));
        assert_ne!(id, new_key.response("fixture"));
        assert_ne!(id, keys.model("fixture"));
        assert_ne!(id, keys.boundary(b"fixture"));
        assert_ne!(keys.scope_id(), keys.source(&[1; 24]));
    }
}
