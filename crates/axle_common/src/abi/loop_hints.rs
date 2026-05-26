//! LLVM `!llvm.loop` metadata property names + the kind id used to
//! attach the metadata node to a loop's latch branch.
//!
//! Kept here next to the rest of the ABI surface so the strings the
//! codegen emits match the ones LLVM's loop transformation passes
//! look for — a typo on either side would silently disable the
//! hint. The `VectorizeHint` data type lives in
//! [`crate::vectorize`] (the strings stay ABI-only).
//! LLVM kind id for loop metadata. Passed to
//! `Context::get_kind_id` so the resulting integer can be used
//! with `InstructionValue::set_metadata`.

pub const KIND_LLVM_LOOP: &str = "llvm.loop";

/// Loop vectorization toggle — paired with an `i1` operand:
/// `true` for `@vectorize`, `false` for `@vectorize(disable)`.
/// LLVM's `LoopVectorizePass` reads the same property name and
/// honours whichever boolean comes second.
pub const VECTORIZE_ENABLE: &str = "llvm.loop.vectorize.enable";

/// `@vectorize(width: N)` — paired with an `i32` operand giving
/// the desired SIMD width. LLVM ignores `vectorize.width`
/// entirely if `vectorize.enable` is false, so the codegen
/// emits both properties together.
pub const VECTORIZE_WIDTH: &str = "llvm.loop.vectorize.width";

/// `@unroll(N)` — paired with an `i32` operand giving the unroll
/// factor. LLVM's loop-unroll pass picks this up directly; no
/// implicit toggling property is needed.
pub const UNROLL_COUNT: &str = "llvm.loop.unroll.count";

/// Tag-only property emitted as a single-operand MDNode
/// `!{ !"llvm.loop.unroll.disable" }` (no value). Tells the
/// loop-unroll pass to leave the loop alone regardless of cost
/// model. Used by codegen's auto-hint to cap outer-loop bloat
/// when the body is large and the trip count is small.
pub const UNROLL_DISABLE: &str = "llvm.loop.unroll.disable";
