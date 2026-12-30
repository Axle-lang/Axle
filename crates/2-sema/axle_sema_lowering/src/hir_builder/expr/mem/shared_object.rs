//! The object a `Shared<T>` handle holds, lent for one use: `s.method()` and
//! `read(*s)`.
//!
//! A handle is its object's address: the runtime lays the refcount header *in
//! front of* the object and hands back the pointer past it
//! (`limits::SHARED_HEADER_SIZE`). Seeing the handle as the object is therefore
//! a retyping, a [`CastKind::SharedPayload`] view that codegen emits as nothing.
//! The handle's own node keeps its `Shared<T>` type and its count, so every
//! refcount pass still sees the handle it counts.
//!
//! The view is a loan. The count stays the handle's, so nothing may keep the
//! view: `hir_checks::ownership::shared_view` refuses every place that would.

use axle_hir_core::ops::CastKind;
use axle_hir_core::ty::{HirType, ScalarSignedness};

use axle_hir::expr::{HirCastExpr, HirExpr, HirExprKind};
use axle_hir::program::{HirProgram, HirTypeDef};

use crate::hir_builder::ctx::LowerCtx;

/// The object `handle` holds when it is a `Shared<T>`; `handle` unchanged
/// otherwise.
pub(crate) fn object_view(ctx: &mut LowerCtx, handle: HirExpr) -> HirExpr {
    let HirType::HeapShared(payload) = &handle.ty else {
        return handle;
    };
    let viewed = value_type_of(&ctx.program, payload);
    let span = handle.span;
    ctx.make_expr(
        span,
        viewed.clone(),
        HirExprKind::Cast(HirCastExpr {
            signedness: ScalarSignedness::default(),
            expr: Box::new(handle),
            to: viewed,
            kind: CastKind::SharedPayload,
            narrowing_fit: Default::default(),
        }),
    )
}

/// The type a parameter declared with the payload's name has.
///
/// `Shared<Box>` names its class bare, while a value of type `Box` is a pointer
/// to the object: `Box*`, the one shape that also flows into a parent class. A
/// struct method takes `self` by that same pointer. A trait names its values
/// bare.
fn value_type_of(program: &HirProgram, payload: &HirType) -> HirType {
    let HirType::User(id) = payload else {
        return payload.clone();
    };
    match program.type_def(*id) {
        HirTypeDef::Class { .. } | HirTypeDef::Exception { .. } | HirTypeDef::Struct { .. } => {
            HirType::HeapOwned(Box::new(payload.clone()))
        }
        HirTypeDef::Trait { .. } | HirTypeDef::Enum { .. } | HirTypeDef::Alias { .. } => {
            payload.clone()
        }
    }
}
