//! Access to the embedded `stdlib_meta.bin`.
//!
//! Deserialised once per process. Callers feeding sema borrow the
//! metadata via [`axle_sema::AnalyzeOptions::with_stdlib`] and pass
//! the resulting options to [`axle_sema::analyze_with_opts`].

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

use axle_hir::stdlib_metadata::StdlibMetadata;

static LOAD_FAILED: AtomicBool = AtomicBool::new(false);

/// Lazily deserialise `axle_stdlib::STDLIB_METADATA` once per process.
///
/// A corrupt embedded blob does **not** crash the server: it logs, sets
/// the [`stdlib_load_failed`] flag, and falls back to an empty table so
/// the LSP stays alive with degraded type info (completions / hover lose
/// the stdlib surface) instead of taking the whole process down.
pub fn stdlib() -> &'static StdlibMetadata {
    static CELL: OnceLock<StdlibMetadata> = OnceLock::new();
    CELL.get_or_init(|| {
        let mut meta =
            StdlibMetadata::decode_checked(axle_stdlib::STDLIB_METADATA).unwrap_or_else(|e| {
                tracing::error!(
                    error = %e,
                    "embedded stdlib metadata failed to decode or has a stale schema; \
                     stdlib type info degraded"
                );
                LOAD_FAILED.store(true, Ordering::Relaxed);
                StdlibMetadata::empty()
            });
        merge_runtime_modules(&mut meta);
        meta
    })
}

/// Fold the runtime modules' metadata (`runtime/console` → `Console`, …)
/// into the stdlib view so completion / hover see them. Only modules that
/// introduce a class name not already present are appended — the
/// exception hierarchy (`Object`, `Exception`, …) is already merged into
/// `std/lang` by the stdlib build, and re-adding it would shadow the
/// richer entries in the lazy class index. The merge runs before the
/// index is first built, so the appended modules are indexed too.
fn merge_runtime_modules(meta: &mut StdlibMetadata) {
    let Ok(runtime) = StdlibMetadata::decode_checked(axle_runtime::RUNTIME_METADATA) else {
        return;
    };
    let known: HashSet<String> = meta
        .modules
        .iter()
        .flat_map(|m| m.hir.classes.iter().map(|c| c.name.clone()))
        .collect();
    for module in runtime.modules {
        if module.hir.classes.iter().any(|c| !known.contains(&c.name)) {
            meta.modules.push(module);
        }
    }
}

/// Whether the embedded stdlib metadata failed to decode. The server
/// surfaces this to the client once (via `showMessage`) so the degraded
/// state is visible rather than silent. Forces the one-time decode first.
pub fn stdlib_load_failed() -> bool {
    let _ = stdlib();
    LOAD_FAILED.load(Ordering::Relaxed)
}
