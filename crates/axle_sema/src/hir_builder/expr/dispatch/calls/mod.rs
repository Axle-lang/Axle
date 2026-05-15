//! `f(args)` and `obj.method(args)` lowering.
//!
//! Both lower to `HirExprKind::Call` with a `HirCallTarget` tag.
//!
//! Split into per-concern submodules (audit V2 phase 2):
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

pub use free_function::function_call;
pub use method::method_call;

#[cfg(test)]
#[path = "../calls_tests.rs"]
mod tests;
