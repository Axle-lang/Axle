//! `f(args)` and `obj.method(args)` lowering.
//!
//! Both lower to `HirExprKind::Call` with a `HirCallTarget` tag.
//!
//! Split into per-concern submodules:
//! * [`free_function`]      — `function_call`, the bare-identifier callee
//! * [`scoped_call`]        — a callee written as a `::` path, and the four
//!                            things such a path can address
//! * [`method`]             — `method_call`, `static_method_call`,
//!                            method-resolution + overload-pick helpers
//! * [`trait_dispatch`] — trait-typed receiver method calls
//! * [`signature`]          — arity / arg-type checks + implicit widening
//! * [`return_ty`]          — `resolve_return_type` / `fn_return_type`

mod arg_slots;
pub(crate) mod async_call;
pub(crate) mod checked_narrow;
mod enum_ctor;
mod free_function;
mod method;
/// Argument labels. `pub(crate)` because the allocation path checks a
/// `new Foo(x: 1)` label too, and it lives outside this module.
pub(crate) mod named_args;
mod primitives;
mod scoped_call;
pub(crate) use primitives::lower_property_call;
mod resolution;
mod return_ty;
mod safe_method;
pub(crate) mod safe_nav;
mod shared_call;
mod shared_receiver;
mod signature;
mod static_call;
mod struct_receiver;
mod task_methods;
mod trait_box;
mod trait_dispatch;
pub(crate) mod trait_fallback;
pub(crate) mod unchecked_index;
pub(crate) mod vector_builtins;
mod weak_call;
pub(crate) mod word_access;

pub(crate) use free_function::function_call;
pub(crate) use method::method_call;
pub(crate) use safe_method::safe_method_call;
pub(crate) use signature::{coerce_call_args, wrap_implicit_widening, wrap_nullable_param};
pub(crate) use trait_box::try_box_coercion;

#[cfg(test)]
#[path = "../calls_tests.rs"]
mod tests;
