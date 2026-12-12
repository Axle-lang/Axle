//! Loop unroll / vectorise directive stamped by sema, read by codegen.
//!
//! Combines the source-level `@vectorize(...)` annotation and the
//! heuristic detectors moved out of codegen
//! (`contains_heavy_inner_loop`, `has_non_affine_indexed_read`, …)
//! into a single decision codegen attaches to the loop latch.
//!
//! See `axle_sema_passes::hir_analyses::loop_unroll` for the pass
//! that fills this field.

use std::num::NonZeroU32;

use axle_common::VectorizeHint;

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

    /// `llvm.loop.vectorize.enable = false`, and nothing about unrolling.
    ///
    /// Named for what it emits, not for the reason that produces it: two
    /// different proofs want this same directive. A **strided scatter** is
    /// counter-productive in SIMD (the detector that exists today), and a loop
    /// whose trip count is provably tiny cannot repay a vector body plus an
    /// epilogue — LLVM will assemble seven bytes with a variable vector shift and
    /// a horizontal reduction if nobody says otherwise. A directive named after
    /// one of its producers makes the second one either lie or duplicate it.
    NoVectorize,
}
