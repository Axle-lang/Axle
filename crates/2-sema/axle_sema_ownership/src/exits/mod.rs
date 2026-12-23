//! Exit frames — what every way out of a body runs, answered from one stack.
//!
//! # Role in the pipeline
//!
//! The ledger beside this module bounds a storage at one release. It cannot say
//! *where* that release runs, and a body has many ways out: the end of a block,
//! a `return`, a jump out of a loop, an exception a handler of this body
//! receives, an exception none receives. A consumer that keeps its own stack of
//! frames answers each of those from a separate slice of it, and a way out whose
//! slice is computed wrong releases nothing — silently, because a leak changes no
//! exit code.
//!
//! [`ExitFrames`] is that stack with the slices taken out of the consumer's
//! hands. The consumer says what a block owes ([`ExitFrames::register`]) and
//! which regions it is inside ([`ExitFrames::enter_loop`],
//! [`ExitFrames::enter_handler`]); each way out is then one question with one
//! answer, in the order the entries run.
//!
//! # Entry / exit invariants
//!
//! Entry: frames are opened and closed in the nesting order of the blocks they
//! stand for, and a region is left before the frame it was entered under is
//! closed. Exit: every answer lists entries innermost frame first and last
//! registration first, a region's floor never exceeds the depth of the stack,
//! and the two lists of a [`Raise`] never share a frame. A question the stack
//! cannot answer is an [`ExitFault`], and the stack is left as it was.
//!
//! Language-agnostic (R-09): the entry and what a handler receives are
//! caller generics. Nothing here names an Axle type.

mod fault;
mod frames;
mod leave;
#[cfg(test)]
mod tests;

pub use fault::{ExitFault, Region};
pub use frames::{ExitFrames, FrameSerial};
pub use leave::{Raise, Step};
