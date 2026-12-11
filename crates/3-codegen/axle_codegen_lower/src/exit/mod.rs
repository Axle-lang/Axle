//! Ending a body: the clean-exit chain a function leaves through ([`clean`]),
//! its tagged-return form ([`failure`]), and the questions a lowerer asks
//! before writing the instruction that ends a block ([`termination`]).
//!
//! Every path that returns normally reaches [`clean`] with an [`ExitReason`],
//! so the cleanups, the profiling hook and the return value are emitted once.

mod clean;
mod failure;
pub(crate) mod termination;

pub(crate) use clean::ExitReason;
pub(crate) use failure::FailureTag;

#[cfg(test)]
mod tests;
