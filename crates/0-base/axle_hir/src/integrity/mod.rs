//! What reads a finished program whole, to check it or to tell whether it
//! changed.
//!
//! Each module walks every body with the visitor, which is why they sit above
//! the program they read rather than inside it:
//!
//! - `decision_fields`: the decisions an expression carries, enumerated once
//!   for the dump that prints them and the fingerprint that hashes them.
//! - `fingerprint`: [`hash_program`], what a pass changed that a later stage
//!   reads.
//! - `invariants`: the debug-only structural checks behind
//!   `HirProgram::assert_well_formed`.
//! - `node_id_uniqueness`: [`duplicate_node_ids`], the census the node-keyed
//!   tables rest on.
//!
//! Entry: a program a pass left. Exit: an answer; nothing here writes the
//! program.

pub mod decision_fields;
mod fingerprint;
#[cfg(debug_assertions)]
mod invariants;
mod node_id_uniqueness;

pub use fingerprint::hash_program;
pub use node_id_uniqueness::duplicate_node_ids;
