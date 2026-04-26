//! Access to the embedded `stdlib_meta.bin`.
//!
//! Deserialised once per process. Callers that feed sema will pass a
//! clone to [`axle_sema::analyze_with_stdlib`] (it owns the metadata
//! for a single pass).

use axle_hir::stdlib_metadata::StdlibMetadata;
use std::sync::OnceLock;

/// Lazily deserialise `axle_stdlib::STDLIB_METADATA` once per process.
///
/// Panics if the embedded bytes are corrupted — the LSP binary cannot
/// meaningfully recover from this: without stdlib metadata, type
/// resolution is wrong and downstream diagnostics are misleading. A
/// corrupt binary is a reinstall condition.
pub fn stdlib() -> &'static StdlibMetadata {
    static CELL: OnceLock<StdlibMetadata> = OnceLock::new();
    CELL.get_or_init(|| {
        bincode::deserialize::<StdlibMetadata>(axle_stdlib::STDLIB_METADATA).expect(
            "stdlib_meta.bin embedded in axle-lsp failed to deserialize. \
             The binary is corrupted — please reinstall.",
        )
    })
}
