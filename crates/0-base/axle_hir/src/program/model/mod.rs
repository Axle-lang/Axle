//! The shapes a `HirProgram` holds — declarations, bindings, and the
//! per-declaration annotations sema stamps on them.
//!
//! Entry invariant: every module here defines data, never a query over
//! the container. Exit: `HirProgram` re-exports the items these modules
//! define, so callers keep naming them through `crate::program`.

mod bindings;
mod functions;
pub mod target_tier;
mod type_defs;
mod value_types;

pub use bindings::binding;
pub use functions::{analysis_doors, annotation_value, function, lambda};
pub use type_defs::{dispatch_tables, owned_children, type_def};
pub use value_types::object_address;
