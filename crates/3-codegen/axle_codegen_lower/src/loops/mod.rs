//! Unified loop lowering for `while` / `do-while` / `for`.
//!
//! [`builder::HirLoopBuilder`] captures the variation as [`LoopShape`] and runs
//! the shared plumbing once: allocate the blocks, branch from the preheader,
//! position on the condition block, push a `LoopContext` (via
//! `push_loop_context`), lower the body, branch back, land on the exit block.
//! [`lowerers`] holds the per-statement entry points.

mod builder;
mod bulk_bounds;
mod emit;
mod idiom;
mod lowerers;
mod metadata;
mod precheck;
mod range;
mod shape;

pub(super) use idiom::{lower_array_copy, lower_array_fill, lower_array_move};
pub(crate) use lowerers::{lower_do_while, lower_for_loop, lower_for_of, lower_while};
use shape::LoopShape;

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
