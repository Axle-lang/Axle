//! Vector builtins that compute on lanes: `fma`, the horizontal reductions,
//! the lane-by-lane integer operations and the float-only lane operations, with
//! the runtime trampoline an `fma` takes on a target without the instruction.
//!
//! Entry: the call's shape and its already-lowered operands. Exit: one vector
//! or scalar value computed by an LLVM intrinsic or a halving tree of
//! arithmetic.

pub(in crate::vector_builtins) mod float_lanes;
pub(in crate::vector_builtins) mod fma;
pub(in crate::vector_builtins) mod lanewise;
pub(in crate::vector_builtins) mod reduce;
pub(in crate::vector_builtins) mod runtime_kernel;
