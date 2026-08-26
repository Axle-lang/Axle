//! Control-flow graph structures — the directed-graph mechanism a
//! flow-sensitive analysis runs over.
//!
//! [`cfg::CfgGraph`] is the predecessor accumulator a structured-CFG
//! builder fills; [`structured::StructuredCfg`] wraps it with the
//! loop-frame / jump-target / exit bookkeeping that lowering `if` /
//! `while` / `break` / `continue` / `return` always needs;
//! [`build::StructuredBuilder`] drives both, so a caller describes the shape of
//! a construct and never a node number; and [`dominance`] derives the dominance
//! oracle — the tree itself ([`dominators`]), the frontier, the post-dominance
//! dual and the natural loops — from the finished graph. All of it is pure
//! graph algorithm over caller-minted node ids — no Axle type, so it stays L0
//! (R-09).

pub mod build;
pub mod cfg;
pub mod chain;
pub mod dominance;
pub mod dominators;
pub mod structured;
