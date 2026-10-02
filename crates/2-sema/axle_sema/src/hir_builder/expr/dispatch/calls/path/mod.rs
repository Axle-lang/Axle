//! A callee written as a name or a `::` path.
//!
//! [`free_function`] is the entry: a bare identifier is resolved in one
//! namespace. [`scoped_call`] takes the `::` form, whose segments may address
//! four different things, and [`enum_ctor`] is the variant constructor that
//! walk ends on.

mod enum_ctor;
pub(crate) mod free_function;
pub(crate) mod scoped_call;

pub(crate) use free_function::function_call;
