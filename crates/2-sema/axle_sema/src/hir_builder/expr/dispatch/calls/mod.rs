//! `f(args)` and `obj.method(args)` lowering.
//!
//! Every route ends in a `HirExprKind::Call` carrying a `HirCallTarget` tag,
//! and the folder files by **what the callee is** — the one thing the source
//! text settles before anything is resolved:
//!
//! - [`path`] — a callee written as a name or a `::` path: the bare-identifier
//!   entry [`function_call`], the `::`-path router [`path::scoped_call`], and
//!   the variant constructor an `Enum::Variant(…)` path ends on.
//! - [`method_call`] — a callee hung off a receiver, instance or static,
//!   together with the receiver adaptations it needs and its `?.` form.
//! - [`traits`] — a callee resolved against a trait contract rather than a
//!   class table, and the value→trait box coercion such a slot needs.
//! - [`intrinsics`] — a written callee the compiler interprets rather than
//!   resolves: the primitive-receiver table, the byte-order word accesses, the
//!   unchecked-index and checked-narrow intrinsics, the `Shared` / `Weak`
//!   transitions, the task and future handle surface, and the SIMD builtins.
//! - [`args`] — the machinery every route above runs once the callee is known:
//!   resolution and overload pick, arity and argument-type checks, return type,
//!   the expected-type slot an argument is lowered against, argument labels.
//!
//! Each folder re-exports here the names its callers use, so `calls::<name>`
//! keeps resolving for a module filed one level down.

mod args;
mod called_method;
pub(crate) mod intrinsics;
mod method;
mod path;
mod thread_call;
mod traits;

pub(crate) use args::{
    arg_slots, coerce_call_args, named_args, resolution, return_ty, signature,
    wrap_implicit_widening, wrap_nullable_param,
};
pub(crate) use called_method::CalledMethod;
pub(crate) use intrinsics::{
    async_call, checked_narrow, lower_property_call, primitives, shared_call, task_methods,
    unchecked_index, vector_builtins, weak_call, word_access,
};
pub(crate) use method::{
    declared_call, method_call, safe_method_call, safe_nav, shared_receiver, static_call,
    struct_receiver,
};
pub(crate) use path::function_call;
pub(crate) use traits::{synth_declared_boxes, trait_dispatch, trait_fallback, try_box_coercion};

#[cfg(test)]
mod tests;
