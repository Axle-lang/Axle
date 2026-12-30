//! The call graph, built once: HIR call sites translated to the kernel's
//! graph, and the one resolution of a site to the body it enters.
//!
//! No traversal and no cycle search here: the structure is
//! [`axle_sema_kernel::graph::cfg::CfgGraph`] and the walks over it are
//! `axle_sema_kernel::dataflow`'s. [`suspending`] is the one submodule that
//! closes a fact over the graph, and it does so by handing the kernel a seed set
//! and a successor closure rather than walking anything itself. The module
//! exists because R-09 forbids the kernel to name `HirProgram`, so "this
//! function calls that one" has to become "node *m* succeeds node *n*" on the
//! Axle side.
//!
//! It refuses to decide one thing: what an *unresolved* site means. Each pass
//! wants its own answer — `may_throw` reads it as "may throw", `nofree` as "may
//! free", `suspending` as "does not suspend" for an ordinary caller and as a
//! refusal for a machine body — so [`edge::CallEdge`] reports **why** a
//! resolution missed and each pass applies its own direction. A default here
//! would be the drift this module removes.

mod graph;
mod resolution;
pub mod suspending;
pub mod writes;

pub use graph::{edge, from_hir, param_index, sites};

pub use resolution::{released, resolve, trait_rows};
