//! The six checks, answering between them what a page wrote: does the link
//! land, does the anchor exist, does the section exist, does the path exist,
//! does the line citation reach, does the name exist, does the Rust path lead
//! somewhere in the workspace — and does a generated inventory still describe
//! the tree it counts.
//!
//! They share one discipline — a check reports only what it can decide from a
//! closed set — and each returns its findings alongside the number of
//! references it examined, so a run that examined nothing is visible as such
//! rather than reading as a clean tree.
//!
//! [`inventory`] is the one that also writes: it owns the registry of the
//! pages it guards and regenerates their blocks, which is how a page is
//! created and how a drifted one is repaired.

pub mod brace_list;
pub mod inventory;
pub mod links;
pub mod module_paths;
pub mod paths;
pub mod sections;
pub mod symbols;
