//! Control-flow graph structures — the directed-graph mechanism a
//! flow-sensitive analysis runs over.
//!
//! [`cfg::CfgGraph`] is the predecessor accumulator a structured-CFG
//! builder fills; [`dominators`] derives the immediate-dominator tree from
//! that graph so an analysis can prove "block A always runs before block
//! B". Both are pure graph algorithms over caller-minted node ids — no
//! Axle type, so they stay L0 (R-09).

pub mod cfg;
pub mod dominators;
