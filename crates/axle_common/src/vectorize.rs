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
/// The MVP recognises the two cases the LLVM loop pipeline reads
/// directly off `!llvm.loop` operands; richer shapes
/// (`@vectorize(width: N)`, `@unroll(N)`) extend this enum without
/// breaking the AST/HIR field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VectorizeHint {
    /// `@vectorize` — force `llvm.loop.vectorize.enable = true`.
    Enable,
    /// `@vectorize(disable)` — force `llvm.loop.vectorize.disable`.
    Disable,
}
