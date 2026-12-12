//! The blob's codec: the whole graph through bincode's serde adapter, and the
//! door that refuses a blob written for another schema.
//!
//! Entry: a `StdlibMetadata`, or the bytes of one. Exit: the other form, or a
//! typed error. A loader goes through `decode_checked`; plain `decode` accepts
//! any schema, for tooling that inspects an older blob on purpose.

use std::collections::HashMap;
use std::fmt::{self, Display, Formatter};
use std::sync::OnceLock;

use crate::schema::{PreludeSpec, StdlibMetadata, CURRENT_SCHEMA_VERSION};

/// Failure modes of [`StdlibMetadata::decode_checked`].
///
/// Separates a raw bincode error (truncated / corrupt bytes) from a
/// schema-version mismatch (a structurally-valid blob built by a
/// different compiler version) so a loader can word the two cases
/// differently — both reduce to "binary corrupt — reinstall", but the
/// schema case is the one the build-vs-embed asymmetry produces.
#[derive(Debug)]
pub enum MetaDecodeError {
    /// The bytes did not decode as a [`StdlibMetadata`] record.
    Bincode(bincode::error::DecodeError),
    /// The blob decoded but carries a schema the running compiler does
    /// not understand. `found` is the blob's version, `expected` is
    /// [`CURRENT_SCHEMA_VERSION`].
    SchemaMismatch { found: u32, expected: u32 },
}

impl Display for MetaDecodeError {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Bincode(e) => write!(f, "stdlib metadata failed to decode: {e}"),
            Self::SchemaMismatch { found, expected } => write!(
                f,
                "stdlib metadata schema version {found} does not match the \
                 compiler's expected version {expected}"
            ),
        }
    }
}

impl std::error::Error for MetaDecodeError {}

impl StdlibMetadata {
    /// An empty blob stamped with the current schema version: the "no stdlib
    /// loaded" fallback of tests and of a build that has produced none.
    pub fn empty() -> Self {
        Self {
            schema_version: CURRENT_SCHEMA_VERSION,
            modules: Vec::new(),
            prelude: PreludeSpec::default(),
            internal_functions: HashMap::new(),
            class_index: OnceLock::new(),
        }
    }

    /// Serialize through bincode 2's serde adapter using the standard
    /// (varint) config. The single source of truth for the wire format
    /// — build scripts and consumers MUST go through this pair.
    pub fn encode(&self) -> Result<Vec<u8>, bincode::error::EncodeError> {
        bincode::serde::encode_to_vec(self, bincode::config::standard())
    }

    /// Deserialize a blob produced by [`Self::encode`].
    ///
    /// Rejects any input not fully consumed: `encode` always produces a
    /// buffer with no residue, so trailing bytes after a complete
    /// record signal a corrupt / concatenated blob rather than a valid
    /// payload. Accepts any `schema_version` — a loader that requires
    /// the current schema uses [`Self::decode_checked`].
    pub fn decode(bytes: &[u8]) -> Result<Self, bincode::error::DecodeError> {
        let (value, consumed) =
            bincode::serde::decode_from_slice(bytes, bincode::config::standard())?;
        if consumed != bytes.len() {
            return Err(bincode::error::DecodeError::Other(
                "stdlib metadata blob has trailing bytes after a complete record",
            ));
        }
        Ok(value)
    }

    /// Decode and reject a stale schema. Returns
    /// [`MetaDecodeError::SchemaMismatch`] — the loud, typed failure a
    /// loader turns into "binary corrupt — reinstall" — when the blob's
    /// `schema_version` does not match [`CURRENT_SCHEMA_VERSION`].
    ///
    /// # Errors
    ///
    /// - [`MetaDecodeError::Bincode`] if the bytes do not decode.
    /// - [`MetaDecodeError::SchemaMismatch`] if the schema version
    ///   differs from the compiler's.
    pub fn decode_checked(bytes: &[u8]) -> Result<Self, MetaDecodeError> {
        let meta = Self::decode(bytes).map_err(MetaDecodeError::Bincode)?;
        if meta.schema_version != CURRENT_SCHEMA_VERSION {
            return Err(MetaDecodeError::SchemaMismatch {
                found: meta.schema_version,
                expected: CURRENT_SCHEMA_VERSION,
            });
        }
        Ok(meta)
    }
}
