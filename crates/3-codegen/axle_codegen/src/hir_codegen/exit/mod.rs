//! Ending a body: the clean-exit chain a function leaves through, and the
//! questions a lowerer asks before writing the instruction that ends a block.
//!
//! [`clean`] is the one canonical exit — every path that returns normally
//! reaches it with an [`ExitReason`](clean::ExitReason), so the cleanups,
//! the profiling hook and the return value are emitted once rather than at
//! each `return`. [`failure`] writes the same value back at the tag a fallible
//! signature declares. [`termination`] answers whether the current block is
//! already sealed and which function is being built, the two facts a lowerer
//! consults before a fall-through it may not be allowed to write.

mod clean;
mod failure;
pub(crate) mod termination;

pub(in crate::hir_codegen) use clean::ExitReason;
pub(in crate::hir_codegen) use failure::FailureTag;
