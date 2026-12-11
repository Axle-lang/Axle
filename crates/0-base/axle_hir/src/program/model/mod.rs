//! The shapes a `HirProgram` holds — declarations, bindings, and the
//! per-declaration annotations sema stamps on them.
//!
//! Entry invariant: every module here defines data, never a query over
//! the container. Exit: `HirProgram` re-exports the items these modules
//! define, so callers keep naming them through `crate::program`.

pub mod analysis_doors;
pub mod annotation_value;
pub mod binding;
mod binding_doors;
pub mod destructors;
pub mod dispatch_tables;
mod equality_shape;
pub mod function;
mod function_inline_gate;
mod function_methods;
mod function_windows;
pub mod lambda;
pub mod object_address;
pub mod owned_children;
mod param_rights;
pub mod type_def;
mod type_def_accessors;
mod type_def_param_abi;
pub mod value_type;
