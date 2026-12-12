//! The import graph of a crate's top-level modules, shared by the rules that
//! hold one crate to a shape: no mutual pair in the runtime, no upward read in
//! the HIR.
//!
//! [`graph`] decides which module owns a file and assembles the edges,
//! [`mentions`] reads the names one file reaches at the crate root, and
//! [`root_names`] attributes a name the root re-exports to the module it comes
//! from.

mod graph;
mod mentions;
mod root_names;

pub(super) use graph::{CrateDir, ModuleGraph};
