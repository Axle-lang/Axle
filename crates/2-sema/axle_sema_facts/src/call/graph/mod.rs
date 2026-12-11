//! The call graph itself: what an edge is, the translation of the HIR's call
//! sites into the kernel's graph, the numbering of its parameter nodes, and what
//! a build is asked and returns.

pub mod edge;
pub mod from_hir;
pub mod param_index;
pub mod sites;
