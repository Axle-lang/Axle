//! Side tables that record trait-provided method bodies for value-receiver
//! dispatch, stamped by sema and read by codegen (CONV-001).
//!
//! A method call that does not resolve to a class method table entry may
//! still be supplied by a trait the receiver satisfies — an impl-block method
//! ([`ImplMethod`]) or a grafted default body ([`TraitDefaultImpl`]). Both
//! point at a free `HirFunction` whose leading parameter is the receiver,
//! dispatched as `HirCallTarget::Function`.

use axle_hir_core::ids::{FunctionId, TypeId};
use axle_hir_core::positions::TypeParamIndex;
use axle_hir_core::ty::HirType;

/// One lowered `method => body` arm — the body a trait's impl block gives
/// `method` for a concrete `receiver`. `function` takes the receiver as its
/// leading `self` parameter. See [`crate::program::HirProgram::impl_methods`].
#[derive(Debug, Clone)]
pub struct ImplMethod {
    pub trait_id: TypeId,
    pub receiver: HirType,
    /// The contract method this body answers.
    pub method: String,
    pub function: FunctionId,
}

/// A trait default body grafted onto a declarer that omits the method.
/// See [`crate::program::HirProgram::trait_default_impls`]. `class_id` is the
/// declarer (a class, struct or enum); `method_name` is the trait contract
/// method; `function` is the lowered free function whose leading param is the
/// receiver.
#[derive(Debug, Clone)]
pub struct TraitDefaultImpl {
    pub class_id: TypeId,
    pub method_name: String,
    /// The trait whose default body this row grafts, when its id was known at
    /// reservation — a local trait declared above the declarer, or a
    /// dependency trait. `None` when the reservation could only name it; a
    /// caller then falls back to the graft function's own signature.
    pub trait_id: Option<TypeId>,
    pub function: FunctionId,
}

/// The type arguments a class states for a trait it lists
/// (`class Counter : Iterator<i32>` records `[i32]`). See
/// [`crate::program::HirProgram::edge_args_of`].
///
/// One row per listed trait; a bare `class C : Iterator` records an empty
/// `args`, which is what lets the arity check count it. `args[i]` binds the
/// trait's `TypeParam(i)`; an instantiation of a generic class carries the row
/// with its own arguments already substituted, so a reader never substitutes
/// twice.
///
/// A trait's own supertrait clause is a row too, owned by the subtrait
/// (`trait Relay<T> : Source<T>` records `[TypeParam(0)]` for `Source`), its
/// arguments in the subtrait's scope.
/// [`crate::program::HirProgram::closure_args_of`] binds them to what a class wrote.
#[derive(Debug, Clone)]
pub struct TraitEdgeArgs {
    /// The type that wrote the clause: a class, or a trait for a supertrait.
    pub class: TypeId,
    /// The trait the clause lists.
    pub trait_id: TypeId,
    /// The arguments the clause applies the trait to, in parameter order.
    pub args: Vec<HirType>,
}

/// A `when T is Bound { fn … }` conditional-method template. See
/// [`crate::program::HirProgram::class_when_methods`]. `class_id` is the generic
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
    pub param_idx: TypeParamIndex,
    pub bound_trait_ids: Vec<TypeId>,
    pub short_name: String,
}

/// One value→trait box: the synthesised single-field class that wraps a
/// header-less value (`value_ty` — a primitive, or a `User` struct/enum) so
/// it carries the `__type_id` RTTI header a trait-typed slot needs, plus the
/// per-method unbox shims its dispatch row points at.
///
/// Recorded by sema's value→trait coercion when such a value flows into a
/// trait-typed slot, and consumed by [`crate::program::HirProgram::trait_box_rows`].
/// The `box_class` is a plain (non-throwable) class whose RTTI tag sits at
/// offset 0 — exactly the shape codegen's trait dispatch loads off a receiver
/// pointer. `shims[i]` is the `FunctionId` to run for the `i`-th trait
/// contract method: it loads the boxed value and tail-calls the concrete
/// body (a primitive impl-block value-self body, or the struct/enum's
/// inherent method / grafted default), passing the receiver in the shape
/// that body's own `self` slot declares.
#[derive(Debug, Clone)]
pub struct TraitBoxRow {
    pub trait_id: TypeId,
    pub value_ty: HirType,
    pub box_class: TypeId,
    pub shims: Vec<FunctionId>,
}
