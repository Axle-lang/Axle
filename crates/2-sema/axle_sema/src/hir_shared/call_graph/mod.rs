//! The call graph, built once: HIR call sites translated to the kernel's
//! graph, and the one resolution of a site to the body it enters.
//!
//! No traversal, no fixpoint and no cycle search here. The structure is
//! [`axle_sema_kernel::graph::cfg::CfgGraph`] and the walks over it are
//! `axle_sema_kernel::dataflow`'s; this module exists only because R-09 forbids
//! the kernel to name `HirProgram`, so "this function calls that one" has to
//! become "node *m* succeeds node *n*" on the Axle side.
//!
//! It refuses to decide one thing: what an *unresolved* site means. Five passes
//! want five answers — `may_throw` reads it as "may throw", `nofree` as "may
//! free" — so [`edge::CallEdge`] reports **why** a resolution missed and each
//! pass applies its own direction. A default here would be the drift this
//! module removes.

pub(crate) mod edge;
pub(crate) mod from_hir;
pub(crate) mod param_index;
pub(crate) mod resolve;
