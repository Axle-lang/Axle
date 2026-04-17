//! Control Flow Graph (CFG) representation and construction.
//!
//! The CFG is the foundation for all safety analyses. Each node is a
//! basic block (sequence of statements with no branches). Edges
//! represent control flow between blocks.
//!
//! Split into three thematic modules:
//! - [`block`] — `BlockId` and `BasicBlock`.
//! - [`traversal`] — `CFG` struct: block lookup, topological
//!   traversal, successor/predecessor relations.
//! - [`builder`] — `CfgBuilder`: statement-walking construction.

mod block;
mod builder;
mod traversal;

#[cfg(test)]
mod tests;

pub use block::{BasicBlock, BlockId};
pub use builder::CfgBuilder;
pub use traversal::CFG;
