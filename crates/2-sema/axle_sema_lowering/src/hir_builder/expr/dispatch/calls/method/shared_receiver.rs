//! `s.method()` on a `Shared<T>` handle — the payload's own method, called on
//! the payload.
//!
//! A `Shared<T>` handle is the payload's address: the runtime lays its
//! refcount header *in front of* the object and hands back the pointer past
//! it (`limits::SHARED_HEADER_SIZE`), which is why `s.field` already reads the
//! object with the same access as on a plain `T`. A method of `T` takes that
//! same address as `self`, so the call is the object's own call. The receiver
//! is wrapped in a [`CastKind::SharedPayload`] view typed as the payload,
//! which codegen emits as nothing: the handle's own node keeps its
//! `Shared<T>` type, so every pass reading it still sees a counted handle.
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
use axle_hir_core::ops::CastKind;
use axle_hir_core::ty::{HirType, ScalarSignedness};

use axle_hir::expr::{HirCastExpr, HirExpr, HirExprKind};
use axle_hir::program::HirTypeDef;

use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;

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
    let HirType::HeapShared(payload) = &recv.ty else {
        return recv;
    };
    let payload = (**payload).clone();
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
    let viewed = viewed_type(ctx, payload);
    let span = recv.span;
    ctx.make_expr(
        span,
        viewed.clone(),
        HirExprKind::Cast(HirCastExpr {
            signedness: ScalarSignedness::default(),
            expr: Box::new(recv),
            to: viewed,
            kind: CastKind::SharedPayload,
            narrowing_fit: Default::default(),
        }),
    )
}

/// The type the handle is viewed at as a receiver.
///
/// A class value is already its object's address, so the payload type is the
/// receiver. A struct method takes `self` by address — what
/// `struct_receiver::value_receiver_as_ptr` builds for a struct value — and
/// the handle already is that address, so the view is the pointer to the
/// struct, never the struct value, whose address would be the view's own.
fn viewed_type(ctx: &LowerCtx, payload: HirType) -> HirType {
    let is_struct = matches!(&payload, HirType::User(id)
        if matches!(ctx.program.type_def(*id), HirTypeDef::Struct { .. }));
    if is_struct {
        HirType::HeapOwned(Box::new(payload))
    } else {
        payload
    }
}
