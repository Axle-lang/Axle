//! Control-flow graph structures — the directed-graph mechanism a
//! flow-sensitive analysis runs over.
//!
//! [`cfg::CfgGraph`] is the predecessor accumulator a structured-CFG
//! builder fills; [`structured::StructuredCfg`] wraps it with the
//! loop-frame / jump-target / exit bookkeeping that lowering `if` /
//! `while` / `break` / `continue` / `return` always needs; and
//! [`dominators`] derives the immediate-dominator tree from the graph so an
//! analysis can prove "block A always runs before block B". All three are
//! pure graph algorithms over caller-minted node ids — no Axle type, so
//! they stay L0 (R-09).

pub mod cfg;
pub mod dominators;
pub mod structured;
