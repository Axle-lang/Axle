//! Loop-level SIMD / unrolling hints carried from source down to
//! codegen.
//!
//! `@vectorize` and `@vectorize(disable)` annotations on `for` /
//! `for-of` / `while` / `do-while` statements travel through the
//! pipeline as a `VectorizeHint` value: the parser stores it on the
//! AST loop variant, sema copies it into the matching HIR variant,
//! and codegen attaches an `!llvm.loop` metadata node to the latch
//! branch carrying the corresponding `llvm.loop.vectorize.*`
//! property string.
//!
//! Kept in `axle_common` (L1) so the type stays free of
//! infrastructure deps — the codegen-side metadata constants live
//! next to it in [`crate::abi::loop_hints`].

/// User-visible vectorization hint attached to a loop.
///
/// Each variant maps to a distinct `!llvm.loop` property emitted by
/// `axle_codegen::hir_codegen::loops::metadata::attach_loop_metadata`.
/// Stays an `enum` rather than a flag-bag struct because each
/// annotation is mutually exclusive in the source syntax — a loop
/// gets one of `@vectorize`, `@vectorize(disable)`,
/// `@vectorize(width: N)` or `@unroll(N)`. A future combined form
/// (`@vectorize(width: 8) @unroll(2)` stacked) would refactor this
/// to a struct without breaking the AST/HIR field shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum VectorizeHint {
    /// `@vectorize` — force `llvm.loop.vectorize.enable = true`.
    Enable,
    /// `@vectorize(disable)` — force `llvm.loop.vectorize.enable = false`.
    Disable,
    /// `@vectorize(width: N)` — pin the vectorization width to `N`
    /// lanes (`llvm.loop.vectorize.width = i32 N` plus implicit
    /// `vectorize.enable = true`). Sema rejects a width above the
    /// compiling machine's largest lane count (E0292); a width that
    /// fits but is not a power of two reaches LLVM, which rejects it
    /// at the loop pass.
    Width(u32),
    /// `@unroll(N)` — request a loop unroll factor of `N`
    /// (`llvm.loop.unroll.count = i32 N`). `N == 1` is a no-op,
    /// `N == 0` would mean "fully unroll" in LLVM but we surface
    /// only positive counts here — the parser rejects 0.
    Unroll(u32),
    /// Codegen-internal: `llvm.loop.unroll.disable`. Not reachable
    /// from source syntax — auto-attached by
    /// [`auto_hint::is_outer_pass_loop`] on small-trip-count outer
    /// loops whose body would otherwise be fully unrolled into
    /// hundreds of duplicated IR lines for zero perf benefit on a
    /// memory-bound workload.
    UnrollDisable,
}
