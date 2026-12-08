//! Declaration lowering — wiring for the slice that turns a declaration into a
//! document.
//!
//! The dispatcher routes a declaration to the function, binding, `use` or
//! aggregate lowerer; type syntax lives in [`types`]. This module declares the
//! submodules and re-exports the surface the statement and expression
//! lowerers consume.

mod aggregates;
mod annotations;
mod binding;
mod dispatch;
mod enclosure;
pub(super) mod extern_block;
mod function;
mod head;
mod member_span;
mod members;
pub mod types;
mod use_decl;
pub(super) mod uses;

pub use binding::{destructure_doc, var_decl_doc, DeclEnd};
pub use dispatch::lower_decl;
