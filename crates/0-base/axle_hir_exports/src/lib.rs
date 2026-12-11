//! Layer: L1 — Data / core — types and traits, no side effects.
//! Depends on: axle_common (L0), axle_hir_core (L0), axle_hir (L1).
//!
//! What a precompiled library exports to the compilations that import it — the
//! payload of `stdlib_meta.bin`, and of the runtime's preloaded modules.
//!
//! Produced by the library's build pipeline and embedded verbatim in `axle.exe`
//! via `include_bytes!`. Sema reads it once at process start (through a
//! `OnceLock`) to populate the prelude and expose the library's symbols to user
//! code without ever re-parsing an `.axle` file.
//!
//! Design rules:
//!
//! - Every type in this module implements `Serialize + Deserialize`
//!   via serde so a single [`StdlibMetadata::encode`] /
//!   [`StdlibMetadata::decode`] round-trips the whole graph through
//!   bincode 2's serde adapter.
//! - HIR types are mirrored as **shallow export structs** rather
//!   than re-using the full `HirType` / `HirFunction` types — the
//!   latter hold `Box<Self>` / `Vec<HirStmt>` trees that aren't
//!   meant to leave the compile session. [`HirTypeRef`] covers the
//!   shallow subset that user programs actually observe at link
//!   time.
//! - `schema_version` is a monotonic integer. Bumping it invalidates
//!   every previously built `stdlib_meta.bin`. [`StdlibMetadata::decode_checked`]
//!   compares it against [`CURRENT_SCHEMA_VERSION`] and refuses a
//!   mismatch loudly with [`MetaDecodeError::SchemaMismatch`]: a
//!   `axle.exe` with stale metadata is broken by construction. The
//!   loaders (`axle_cli`, `axle_lsp`) go through `decode_checked`;
//!   plain [`StdlibMetadata::decode`] accepts any schema for tooling
//!   that inspects an older blob deliberately.
//!
//! Layout:
//! - `schema`: every serialisable data shape, and the schema version.
//! - `codec`: `encode`, `decode`, and `decode_checked`, which refuses a blob of
//!   another schema.
//! - `lookup`: the searches by name and by module path.
//! - `defaults`: [`StdlibMetadata::with_defaults`].

mod codec;
mod defaults;
mod lookup;
mod schema;
#[cfg(test)]
mod tests;

pub use codec::MetaDecodeError;
pub use lookup::StdlibKind;
pub use schema::*;
