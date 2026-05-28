//! Shared helpers for the fuzz targets.
//!
//! Each `fuzz_targets/*.rs` is its own binary, so common code is
//! brought in via `#[path = "common.rs"] mod common;` from the
//! target file. Avoids the previous copy-paste of
//! `merged_stdlib_metadata()` between `fuzz_sema` and `fuzz_codegen`
//! — a change to the merge logic now lives in one place.

use std::sync::OnceLock;

/// Cache the merged stdlib + runtime metadata across iterations —
/// re-deserialising on every fuzz call would dominate the wall
/// clock and starve the corpus.
///
/// Goes through `StdlibMetadata::{encode,decode}` (the canonical
/// bincode-2 + varint config pair) — the previous code reached
/// directly for `bincode::deserialize` (bincode 1.3 fixed-int
/// config), which silently mismatched the build-script encoder and
/// would `UnexpectedEof` on the first byte of every blob.
pub fn merged_stdlib_metadata() -> &'static axle_hir::stdlib_metadata::StdlibMetadata {
    static CELL: OnceLock<axle_hir::stdlib_metadata::StdlibMetadata> = OnceLock::new();
    CELL.get_or_init(|| {
        let mut merged =
            axle_hir::stdlib_metadata::StdlibMetadata::decode(axle_stdlib::STDLIB_METADATA)
                .expect("fuzz harness: stdlib_meta.bin failed to deserialise");
        if !axle_runtime::RUNTIME_METADATA.is_empty() {
            if let Ok(runtime) =
                axle_hir::stdlib_metadata::StdlibMetadata::decode(axle_runtime::RUNTIME_METADATA)
            {
                let mut modules = runtime.modules;
                modules.extend(std::mem::take(&mut merged.modules));
                merged.modules = modules;
            }
        }
        merged
    })
}
