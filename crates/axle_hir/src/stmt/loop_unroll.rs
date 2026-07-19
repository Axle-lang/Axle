//! Loop unroll / vectorise directive stamped by sema, read by codegen.
//!
//! Combines the source-level `@vectorize(...)` annotation and the
//! heuristic detectors moved out of codegen
//! (`contains_heavy_inner_loop`, `has_non_affine_indexed_read`, …)
//! into a single decision codegen attaches to the loop latch.
//!
//! See `axle_sema::hir_analyses::loop_unroll` for the pass
//! that fills this field.

use axle_common::VectorizeHint;
use std::num::NonZeroU32;

/// Final unroll / vectorise directive. Codegen lowers each variant
/// to a precise `!llvm.loop` metadata node — no inspection of the
/// loop body is performed downstream.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum LoopUnrollDirective {
    /// No directive — LLVM's UnrollPass decides freely.
    #[default]
    Inherit,

    /// Source-level `@vectorize(...)` annotation. Absolute priority
    /// over heuristic detectors.
    Source(VectorizeHint),

    /// `llvm.loop.unroll.disable` — the loop must not be unrolled.
    /// Typically: a short-trip outer loop wrapping a heavy inner
    /// body where unrolling K times yields zero perf gain.
    Disable,

    /// `llvm.loop.unroll.count = N`. Used for the random-access
    /// detector (`arr[v]` reads through a mutable index) which
    /// benefits from a higher unroll factor than LLVM's default.
    Boost(NonZeroU32),

    /// `llvm.loop.vectorize.enable = false` + `unroll.disable` — for
    /// patterns proven counter-productive in SIMD (strided scatters).
    Scatter,
}
