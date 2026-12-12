//! Adapt a method-call value receiver to the pointer `self` the callee
//! expects.
//!
//! A class instance is already a pointer (`HeapOwned<User>`), so it passes
//! through unchanged. A **struct** value is bare `User(id)`: its inherent
//! methods take `self` as a pointer to the caller's storage (static
//! dispatch, value type), so the receiver is wrapped in `&receiver`
//! (`AddrOf`, typed `HeapOwned<User>`). That is what lets a `mut self`
//! method write through to the caller's binding, and it keeps the argument
//! type matching the injected `self` parameter. Only a bare `User(id)`
//! whose definition is a `Struct` is wrapped — every other receiver shape
//! is returned verbatim.

use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::HirTypeDef;

use crate::hir_builder::ctx::LowerCtx;

/// Wrap a struct value receiver in `&receiver` so it reaches the method as
/// the pointer `self` its signature declares; leave any other receiver
/// (class pointer, primitive) unchanged.
pub(crate) fn value_receiver_as_ptr(ctx: &mut LowerCtx, receiver: HirExpr) -> HirExpr {
    let HirType::User(id) = receiver.ty else {
        return receiver;
    };
    let is_struct = matches!(
        ctx.program.types.get(id.0 as usize).map(|(_, d)| d),
        Some(HirTypeDef::Struct { .. })
    );
    if !is_struct {
        return receiver;
    }
    let span = receiver.span;
    let ptr_ty = HirType::HeapOwned(Box::new(HirType::User(id)));
    ctx.make_expr(span, ptr_ty, HirExprKind::AddrOf(Box::new(receiver)))
}
