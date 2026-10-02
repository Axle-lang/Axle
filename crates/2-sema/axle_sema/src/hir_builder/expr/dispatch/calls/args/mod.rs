//! The argument and target machinery a call route runs once the callee is
//! known.
//!
//! - [`resolution`] — resolve a `(defining class, MethodId, FunctionId)` triple
//!   by walking the receiver class's inheritance chain, and pick the overload
//!   the written arguments select.
//! - [`signature`] — arity and argument-type checks, and the implicit-widening
//!   cast wrapper a numeric arg / param mismatch needs.
//! - [`return_ty`] — the return type of a resolved target.
//! - [`arg_slots`] — expected-type propagation for an argument whose shape has
//!   no type of its own until the parameter gives it one.
//! - [`named_args`] — the written label a `new Foo(x: 1)` carries.
//!
//! Re-exported flat at the folder's root, so `calls::<name>` keeps resolving
//! wherever a module is filed.

pub(crate) mod arg_slots;
pub(crate) mod named_args;
pub(crate) mod resolution;
pub(crate) mod return_ty;
pub(crate) mod signature;

pub(crate) use signature::{coerce_call_args, wrap_implicit_widening, wrap_nullable_param};
