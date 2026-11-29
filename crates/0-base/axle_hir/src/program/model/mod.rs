//! The shapes a `HirProgram` holds — declarations, bindings, and the
//! per-declaration annotations sema stamps on them.
//!
//! Entry invariant: every module here defines data, never a query over
//! the container. Exit: `HirProgram` re-exports the items these modules
//! define, so callers keep naming them through `crate::program`.

pub mod alloc_strategy;
pub mod analysis_doors;
pub mod annotation_value;
pub mod async_drop;
pub mod binding;
mod binding_doors;
pub mod body_keep;
pub mod caller_elements;
pub mod destructors;
pub mod dispatch_tables;
mod equality_shape;
pub mod function;
pub mod function_hints;
mod function_inline_gate;
pub mod function_kind;
mod function_methods;
mod function_windows;
pub mod lambda;
pub mod object_address;
pub mod owned_children;
pub mod param_passing;
mod param_rc_convention;
mod param_rights;
pub mod reach;
pub mod type_def;
mod type_def_accessors;
pub mod upsert;
pub mod value_type;
