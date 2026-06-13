//! `f(args)` and `obj.method(args)` lowering.
//!
//! Both lower to `HirExprKind::Call` with a `HirCallTarget` tag.
//!
//! Split into per-concern submodules:
//! * [`free_function`] — `function_call` + scoped-path flattening
//! * [`method`]        — `method_call`, `static_method_call`,
//!                       method-resolution + overload-pick helpers
//! * [`signature`]     — arity / arg-type checks + implicit widening
//! * [`return_ty`]     — `resolve_return_type` / `fn_return_type`

mod free_function;
mod method;
mod primitives;
mod return_ty;
mod signature;
mod task_methods;
mod vector_builtins;
mod weak_call;

pub(crate) use free_function::function_call;
pub(crate) use method::method_call;
pub(crate) use signature::wrap_implicit_widening;

#[cfg(test)]
#[path = "../calls_tests.rs"]
mod tests;
