//! Access to the embedded `stdlib_meta.bin`.
//!
//! Deserialised once per process. Callers feeding sema borrow the
//! metadata via [`axle_sema::AnalyzeOptions::with_stdlib`] and pass
//! the resulting options to [`axle_sema::analyze_with_opts`].

use axle_hir::stdlib_metadata::StdlibMetadata;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

static LOAD_FAILED: AtomicBool = AtomicBool::new(false);

/// Lazily deserialise `axle_stdlib::STDLIB_METADATA` once per process.
///
/// A corrupt embedded blob does **not** crash the server: it logs, sets
/// the [`stdlib_load_failed`] flag, and falls back to an empty table so
/// the LSP stays alive with degraded type info (completions / hover lose
/// the stdlib surface) instead of taking the whole process down.
pub fn stdlib() -> &'static StdlibMetadata {
    static CELL: OnceLock<StdlibMetadata> = OnceLock::new();
    CELL.get_or_init(
        || match StdlibMetadata::decode(axle_stdlib::STDLIB_METADATA) {
            Ok(meta) => meta,
            Err(e) => {
                tracing::error!(
                    error = %e,
                    "embedded stdlib metadata failed to decode; stdlib type info degraded"
                );
                LOAD_FAILED.store(true, Ordering::Relaxed);
                StdlibMetadata::empty()
            }
        },
    )
}

/// Whether the embedded stdlib metadata failed to decode. The server
/// surfaces this to the client once (via `showMessage`) so the degraded
/// state is visible rather than silent. Forces the one-time decode first.
pub fn stdlib_load_failed() -> bool {
    let _ = stdlib();
    LOAD_FAILED.load(Ordering::Relaxed)
}
