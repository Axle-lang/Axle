//! The shape every synthesised stdlib constructor shares — how `self`
//! crosses the ABI, which `method_tables` key the ctor is filed under, and
//! how the user arguments are materialised as parameters.
//!
//! One decision point per fact, consulted by each of the ctor synthesisers in
//! [`super::register`]: the answers hinge on whether the class is an
//! `i64`-backed handle class, and a synthesiser that re-derived one of them
//! could disagree with the others on the same class — a stripped real
//! receiver, or a heap ctor keyed under the handle slot.

use axle_common::abi::stdlib_naming::CTOR_METHOD_KEY;
use axle_diagnostics::Span;
use axle_hir_core::ids::{ParamId, TypeId};
use axle_hir_core::naming::{synthetic_arg_name, CTOR_NAME};
use axle_hir_core::verdict::{BodyKeep, SelfAbiKind};

use axle_ast::declaration::OwnershipKind;
use axle_hir::program::HirParameter;
use axle_hir_exports::HirTypeRef;

use super::type_ref::lower_type_ref;
use crate::hir_builder::ctx::LowerCtx;

/// The receiver (`self`) parameter for a synthesised stdlib ctor.
///
/// One decision point for every ctor synthesiser so the self ABI can
/// never silently disagree across the three forms. A **handle class**
/// (`i64`-backed, registered in `stdlib_handle_classes`) takes a
/// by-value `User(class)` self — the native `_new(args) -> i64` shim
/// receives no receiver, and `read::function::abi_params` strips this
/// exact `User(class)` slot before emitting the LLVM signature.
///
/// Every other class (exception roots, body-bearing regular heap classes)
/// crosses the receiver as a `HeapOwned<User(class)>` struct pointer — the
/// shape the allocation's constructor call prepends and the compiled `__ctor` body expects. A
/// by-value self on a non-handle class would make codegen decode the passed
/// struct pointer as an inline value and corrupt it.
pub(super) fn ctor_self_param(
    ctx: &LowerCtx,
    class_id: TypeId,
    self_id: ParamId,
    span: Span,
) -> HirParameter {
    let base = if ctx.program.stdlib_handle_classes.contains(&class_id) {
        HirParameter::self_param(class_id, span)
    } else {
        HirParameter::self_ptr(class_id, span)
    };
    HirParameter {
        id: self_id,
        ..base
    }
}

/// How the receiver of a synthesised stdlib ctor crosses the ABI — the same
/// decision [`ctor_self_param`] makes, stated as the contract rather than as a
/// type, so codegen reads it instead of re-deriving it from the function's name
/// and its first parameter's type.
///
/// A **handle class**'s ctor keeps a synthetic `self` the LLVM signature does
/// not take: the native `_new(args) -> i64` shim allocates the handle and
/// returns it, so sema holds the slot only for the arity rule and codegen
/// strips it. Every other class passes the receiver as a struct pointer.
///
/// Kept beside [`ctor_self_param`] because the two must answer for the same
/// class alike — a stripped real receiver leaves the callee reading its first
/// argument as `self`, and an unstripped synthetic one makes the declaration
/// disagree with every call site.
pub(super) fn ctor_self_abi(ctx: &LowerCtx, class_id: TypeId) -> SelfAbiKind {
    if ctx.program.stdlib_handle_classes.contains(&class_id) {
        SelfAbiKind::SynthesizedNotPassed
    } else {
        SelfAbiKind::Pointer
    }
}

/// The `method_tables` key under which a synthesised ctor is registered.
///
/// One decision point for every ctor synthesiser so the dual-key
/// convention can never silently disagree across the ctor forms. A
/// **handle class** (`i64`-backed) has no mangled `__ctor` — only a
/// native `_new` symbol — so its ctor is keyed under
/// `stdlib_naming::CTOR_METHOD_KEY` (`"new"`), the second key `ctor_check`
/// probes when a class's own is absent.
///
/// Every other class (exception roots, body-bearing regular heap classes,
/// generic reconstructions) keys under `naming::CTOR_NAME` (`"__ctor"`),
/// the slot constructor resolution (`check_ctor_signature_on`) consults.
///
/// Deciding by handle-class-ness here mirrors [`ctor_self_param`]: a heap ctor
/// mistakenly keyed under `"new"` (or vice versa) would make `new Class(args)`
/// unresolvable.
pub(super) fn ctor_table_key(ctx: &LowerCtx, class_id: TypeId) -> &'static str {
    if ctx.program.stdlib_handle_classes.contains(&class_id) {
        CTOR_METHOD_KEY
    } else {
        CTOR_NAME
    }
}

/// The parameters a constructor lists before its value arguments: the receiver.
const CTOR_RECEIVER_SLOTS: usize = 1;

/// Restate on a constructor's value parameters what its compiled body does
/// with each ([`HirClassExport::ctor_kept_params`], which lists no receiver).
///
/// Only a constructor whose body lives in `stdlib.bc` has a row: the caller
/// must learn from it that `new C(buffer)` kept the buffer, since the
/// declaration it is handed borrows every argument.
///
/// [`HirClassExport::ctor_kept_params`]: axle_hir_exports::HirClassExport::ctor_kept_params
pub(super) fn stamp_ctor_body_keeps(params: &mut [HirParameter], kept: &[BodyKeep]) {
    let value_params = params.iter_mut().skip(CTOR_RECEIVER_SLOTS);
    for (param, keep) in value_params.zip(kept) {
        param.set_body_keep(*keep);
    }
}

/// Restate on a constructor's value parameters the convention each was
/// declared with, where the export carries one. A parameter the row does not
/// reach stays borrowed.
pub(super) fn restate_ctor_conventions(params: &mut [HirParameter], declared: &[OwnershipKind]) {
    let value_params = params.iter_mut().skip(CTOR_RECEIVER_SLOTS);
    for (param, ownership) in value_params.zip(declared) {
        param.ownership = *ownership;
    }
}

/// Append one HIR parameter per metadata type to `params`, after the
/// implicit `self` slot the caller has already pushed.
///
/// One decision point for the user-argument shape shared by every ctor
/// synthesiser (native `_new` stub, external `__ctor`, defined empty
/// ctor): each argument fresh-allocates its [`ParamId`], takes the
/// positional `synthetic_arg_name(i)`, resolves its type through
/// [`lower_type_ref`], and defaults its ownership. Factored so the three
/// forms cannot drift on arg naming / id allocation / ownership.
pub(super) fn push_ctor_arg_params(
    ctx: &mut LowerCtx,
    params: &mut Vec<HirParameter>,
    param_tys: &[HirTypeRef],
    span: Span,
) {
    for (i, p_ty) in param_tys.iter().enumerate() {
        params.push(HirParameter::new(
            ctx.alloc_param_id(),
            synthetic_arg_name(i),
            lower_type_ref(ctx, p_ty, span),
            OwnershipKind::default(),
            span,
        ));
    }
}
