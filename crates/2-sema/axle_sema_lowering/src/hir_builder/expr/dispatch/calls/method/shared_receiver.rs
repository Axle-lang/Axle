//! `s.method()` on a `Shared<T>` handle — the payload's own method, called on
//! the payload.
//!
//! A method of `T` takes the object's address as `self`, which the handle
//! already is ([`shared_object`]): the call is the object's own call.
//!
//! What the handle may lend is a borrow: `self` and `mut self` receive the
//! object for the duration of the call while the handle keeps it alive. An
//! `own self` method would take the object away from every other handle still
//! holding it, and is refused (E0504).
//!
//! Entry: a value receiver, converted and proven non-null by `method_call`.
//! Exit: the handle viewed as its payload, or the receiver unchanged.

use axle_common::OwnershipKind;
use axle_diagnostics::Span;
use axle_hir_core::ids::FunctionId;
use axle_hir_core::ty::HirType;

use axle_hir::expr::HirExpr;

use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::mem::shared_object;

/// `recv` as the receiver the method `callee` takes: the payload of a
/// `Shared<T>` handle, or `recv` unchanged. `method` is the name as written,
/// for the diagnostic.
pub(crate) fn shared_receiver_as_payload(
    ctx: &mut LowerCtx,
    recv: HirExpr,
    callee: FunctionId,
    method: &str,
    method_span: Span,
) -> HirExpr {
    if !matches!(recv.ty, HirType::HeapShared(_)) {
        return recv;
    }
    let takes_own_self = ctx
        .program
        .try_function(callee)
        .and_then(|f| {
            let receiver = f.receiver_param()?;
            f.params.iter().find(|p| p.id == receiver)
        })
        .is_some_and(|p| p.ownership == OwnershipKind::Owned);
    if takes_own_self {
        ctx.err(SemanticError::own_self_through_shared(method, method_span));
    }
    shared_object::object_view(ctx, recv)
}
