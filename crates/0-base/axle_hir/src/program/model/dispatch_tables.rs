//! Side tables that record trait-provided method bodies for value-receiver
//! dispatch, stamped by sema and read by codegen (CONV-001).
//!
//! A method call that does not resolve to a class method table entry may
//! still be supplied by a trait the receiver satisfies — an `impl Self`
//! branch ([`ImplSelfMethod`]) or a grafted default body
//! ([`TraitDefaultImpl`]). Both point at a free `HirFunction` whose leading
//! parameter is the receiver, dispatched as `HirCallTarget::Function`.

use crate::{FunctionId, HirType, TypeId};

/// One lowered `impl Self` branch — a trait method body for a concrete
/// `receiver` type, held in `function` (its leading param is the receiver,
/// i.e. `self`). See [`crate::HirProgram::impl_self_methods`].
///
/// **One row answers a single-method trait, and only that.** A row names no
/// method, so a reader that resolves a call must take the row the receiver
/// selects and trust that there is exactly one method it could belong to: the
/// row is keyed on `(trait, receiver)` alone, and every reader of
/// [`crate::HirProgram::impl_self_methods`] is written to that key. A
/// multi-method trait has no such row — sema lowers no branch for one — so a
/// reader here cannot be handed a row whose method it would have to guess.
#[derive(Debug, Clone)]
pub struct ImplSelfMethod {
    pub trait_id: TypeId,
    pub receiver: HirType,
    pub function: FunctionId,
}

/// A trait default body grafted onto a class that omits the method. See
/// [`crate::HirProgram::trait_default_impls`]. `class_id` is the implementing
/// class; `method_name` is the trait contract method; `function` is the
/// lowered free function whose leading param is the class receiver.
#[derive(Debug, Clone)]
pub struct TraitDefaultImpl {
    pub class_id: TypeId,
    pub method_name: String,
    pub function: FunctionId,
}

/// The type arguments a class states for a trait it lists
/// (`class Counter : Iterator<i32>` records `[i32]`). See
/// [`crate::HirProgram::edge_args_of`].
///
/// One row per listed trait; a bare `class C : Iterator` records an empty
/// `args`, which is what lets the arity check count it. `args[i]` binds the
/// trait's `TypeParam(i)`; an instantiation of a generic class carries the row
/// with its own arguments already substituted, so a reader never substitutes
/// twice.
#[derive(Debug, Clone)]
pub struct TraitEdgeArgs {
    pub class: TypeId,
    pub trait_id: TypeId,
    pub args: Vec<HirType>,
}

/// A `when T : Bound { fn … }` conditional-method template. See
/// [`crate::HirProgram::class_when_methods`]. `class_id` is the generic
/// template class; `function` is the lowered template method (kind
/// `Method`, body still carrying `TypeParam`), never placed in the
/// template's own method table. At each `Class<Arg>` instantiation, the
/// method is materialised — cloned with its types substituted and added to
/// the instance's method table — only when `Arg` at `param_idx` satisfies
/// every `bound_trait_id`. `short_name` is the source method name the
/// materialised clone is keyed under for ordinary `obj.method(…)` dispatch.
#[derive(Debug, Clone)]
pub struct WhenMethod {
    pub class_id: TypeId,
    pub function: FunctionId,
    pub param_idx: usize,
    pub bound_trait_ids: Vec<TypeId>,
    pub short_name: String,
}

/// One value→trait box: the synthesised single-field class that wraps a
/// header-less value (`value_ty` — a primitive, or a `User` struct/enum) so
/// it carries the `__type_id` RTTI header a trait-typed slot needs, plus the
/// per-method unbox shims its dispatch row points at.
///
/// Recorded by sema's value→trait coercion when such a value flows into a
/// trait-typed slot, and consumed by [`crate::HirProgram::trait_box_rows`].
/// The `box_class` is a plain (non-throwable) class whose RTTI tag sits at
/// offset 0 — exactly the shape codegen's trait dispatch loads off a receiver
/// pointer. `shims[i]` is the `FunctionId` to run for the `i`-th trait
/// contract method: it loads the boxed value and tail-calls the concrete
/// body (a primitive `impl Self` value-self body, or the struct/enum's
/// inherent method / grafted default), passing the receiver in the shape
/// that body's own `self` slot declares.
#[derive(Debug, Clone)]
pub struct TraitBoxRow {
    pub trait_id: TypeId,
    pub value_ty: HirType,
    pub box_class: TypeId,
    pub shims: Vec<FunctionId>,
}
