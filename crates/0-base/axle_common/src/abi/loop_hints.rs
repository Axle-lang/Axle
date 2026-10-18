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

/// Placeholder occupying slot 0 of a fresh `!llvm.loop` MDTuple before
/// it is patched into a self-reference (`distinct !{!N, ...}`). Its
/// contents are overwritten by `LLVMReplaceMDNodeOperandWith`, so the
/// string is never observed by any LLVM pass — but it is still a name
/// handed to inkwell (`Context::metadata_string`), so it lives here
/// with the rest of the loop-metadata strings rather than inline.
pub const LOOP_ID_PLACEHOLDER: &str = "axle.loop.id";

/// Loop vectorization toggle — paired with an `i1` operand:
/// `true` for `@vectorize`, `false` for `@vectorize(disable)`.
/// LLVM's `LoopVectorizePass` reads the same property name and
/// honours whichever bool comes second.
pub const VECTORIZE_ENABLE: &str = "llvm.loop.vectorize.enable";

/// `@vectorize(width: N)` — paired with an `i32` operand giving
/// the desired SIMD width. LLVM ignores `vectorize.width`
/// entirely if `vectorize.enable` is false, so the codegen
/// emits both properties together.
pub const VECTORIZE_WIDTH: &str = "llvm.loop.vectorize.width";

/// Property naming what the loop produced by **runtime unrolling's remainder**
/// carries: `!{ !"llvm.loop.unroll.followup_remainder", !<property> }`. LLVM gives
/// that remainder loop a fresh loop id holding only `unroll.disable`, so a
/// property the original loop carried (`vectorize.enable = false`) is lost unless
/// it is repeated here, and a later vectorisation pass then vectorises the
/// remainder of a loop that was meant to stay scalar.
pub const UNROLL_FOLLOWUP_REMAINDER: &str = "llvm.loop.unroll.followup_remainder";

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
