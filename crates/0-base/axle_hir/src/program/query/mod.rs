//! Read-side accessors over `HirProgram` — what a question about the
//! container is answered by.
//!
//! Every module here borrows the program and returns an answer; none
//! pushes, mutates or mints. The mutating doors live on `HirProgram`
//! itself.

pub mod accessor;
pub mod binding_queries;
pub mod call_resolve;
pub mod class_queries;
pub mod class_shape;
pub mod function_scan;
pub mod hierarchy;
pub mod launch_storage;
pub mod native_result;
pub mod queries;
pub mod spelled_names;
pub mod trait_call_arms;
pub mod trait_conformance;
pub mod trait_edges;
pub mod trait_queries;
pub mod trait_slot;
pub mod written_value;
