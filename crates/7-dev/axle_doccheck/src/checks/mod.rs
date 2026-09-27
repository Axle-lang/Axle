//! The four reference checks, each answering one question about what a page
//! wrote: does the link land, does the path exist, does the name exist, does
//! the Rust path lead somewhere in the workspace.
//!
//! They share one discipline — a check reports only what it can decide from a
//! closed set — and each returns its findings alongside the number of
//! references it examined, so a run that examined nothing is visible as such
//! rather than reading as a clean tree.

pub mod links;
pub mod module_paths;
pub mod paths;
pub mod symbols;
