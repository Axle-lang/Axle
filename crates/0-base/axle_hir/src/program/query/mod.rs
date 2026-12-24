//! Read-side accessors over `HirProgram` — what a question about the
//! container is answered by.
//!
//! Every module here borrows the program and returns an answer; none
//! pushes, mutates or mints. The mutating doors live on `HirProgram`
//! itself.

mod bindings;
mod calls;
mod classes;
pub mod function_scan;
pub mod queries;
pub mod spelled_names;
mod traits;
pub mod zeroed_value;

pub use calls::{accessor, call_resolve, native_result};
pub use classes::{class_shape, hierarchy};
pub use traits::{trait_call_arms, trait_conformance, trait_queries};
