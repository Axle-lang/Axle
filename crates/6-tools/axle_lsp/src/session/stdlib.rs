//! Access to the embedded `stdlib_meta.bin`.
//!
//! Deserialised once per process. Callers feeding sema borrow the
//! metadata via [`axle_sema::AnalyzeOptions::with_stdlib`] and pass
//! the resulting options to [`axle_sema::analyze_with_opts`].

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

use axle_hir_exports::StdlibMetadata;
use axle_stdlib_drift::fingerprint::SourceDrift;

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

/// Root segment of every path into the stdlib.
const ROOT: &str = "std";

/// What joins the segments of a module path in the metadata.
const MODULE_PATH_SEP: &str = "/";

/// Whether the `use` path `segments` starts in the stdlib.
pub(crate) fn is_rooted(segments: &[&str]) -> bool {
    segments.first() == Some(&ROOT)
}

/// Whether the `use` path `segments` names a module of the stdlib, or a folder of
/// modules.
pub(crate) fn is_module(segments: &[&str]) -> bool {
    is_rooted(segments) && {
        let path = segments.join(MODULE_PATH_SEP);
        let inside = format!("{path}{MODULE_PATH_SEP}");
        let mut modules = stdlib().modules.iter();
        modules.any(|module| module.path == path || module.path.starts_with(&inside))
    }
}

/// Whether the embedded stdlib metadata failed to decode. The server
/// surfaces this to the client once (via `showMessage`) so the degraded
/// state is visible rather than silent. Forces the one-time decode first.
pub fn stdlib_load_failed() -> bool {
    let _ = stdlib();
    LOAD_FAILED.load(Ordering::Relaxed)
}

/// The warning to show when the stdlib embedded in this server no longer
/// matches the sources on disk, or `None` when it does or cannot be known.
///
/// The CLI refuses to compile in that state and `axle-mcp` reports it; a
/// server has no command to refuse, so it tells the editor once. Without it,
/// hover and diagnostics keep answering from `throws` contracts and signatures
/// the stdlib no longer has. An installed server has no source tree to compare
/// against, which is `Unavailable`, not stale.
pub fn stale_stdlib_warning() -> Option<String> {
    match axle_stdlib_drift::source_drift() {
        SourceDrift::Fresh | SourceDrift::Unavailable => None,
        SourceDrift::Stale { .. } => Some(format!(
            "axle-lsp: the stdlib sources under {} changed since this server was \
             built; stdlib types and contracts may be out of date. Rebuild with `{}`.",
            axle_stdlib::STDLIB_SOURCE_DIR,
            REBUILD_COMMAND
        )),
    }
}

/// The command that rebuilds this server against the stdlib on disk.
const REBUILD_COMMAND: &str = "cargo build -p axle_lsp";

#[cfg(test)]
mod tests {
    use super::*;

    /// The false-positive guard: this test runs against the tree the linked
    /// stdlib was built from, so a warning here would be shown to every
    /// developer on a clean checkout.
    #[test]
    fn test_stale_stdlib_warning_on_a_clean_tree_is_none() {
        assert_eq!(stale_stdlib_warning(), None);
    }
}
