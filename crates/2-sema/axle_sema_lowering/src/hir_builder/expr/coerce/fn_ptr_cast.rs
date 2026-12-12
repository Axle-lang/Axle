//! `ptr` ↔ a thin C function pointer — the two casts that make a runtime
//! symbol address callable, and a callback carryable.
//!
//! Pipeline role: consulted by [`super::type_ops::cast`] before the
//! structural classifier. Entry: a lowered operand and a resolved target
//! type. Exit: `Some(node)` when the pair is one of the two, `None` when
//! it is not — the classifier then answers as it always did.
//!
//! # Why both directions, and why both are `unsafe`
//!
//! A loader (`GetProcAddress`, `dlsym`, `vkGetInstanceProcAddr`) hands
//! back an address and nothing else; the cast *to* a function type is what
//! makes it callable. The cast *from* one is how a program carries a
//! callback before it hands it over — a table of them, a field typed
//! `ptr`, an argument to something taking `void*`. One machine word either
//! way, so the pair round-trips exactly.
//!
//! Nothing about either can be checked. The address may be null, may point
//! at a function of a different signature, may not point at code at all.
//! So both earn the same E0707 gate as every other raw-pointer operation,
//! for the reason that gate exists: the confinement is what makes a
//! `grep unsafe` find every such site.

use axle_diagnostics::Span;
use axle_hir_core::ops::CastKind;
use axle_hir_core::ty::{HirType, ScalarSignedness};

use axle_hir::expr::{HirCastExpr, HirExpr, HirExprKind};

use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;

/// Lower `source as to` when the pair is `ptr` ↔ thin function pointer.
pub(in crate::hir_builder) fn try_cast(
    ctx: &mut LowerCtx,
    source: &HirExpr,
    to: &HirType,
    span: Span,
) -> Option<HirExpr> {
    let thin_to_ptr = matches!(source.ty, HirType::Function(ref s) if s.abi.is_thin())
        && matches!(to, HirType::Ptr(_));
    let ptr_to_thin = matches!(to, HirType::Function(ref s) if s.abi.is_thin())
        && matches!(source.ty, HirType::Ptr(_));
    if !thin_to_ptr && !ptr_to_thin {
        return None;
    }
    if ctx.fn_ctx.unsafe_depth == 0 {
        let what = if thin_to_ptr {
            "casting a C function pointer to a raw pointer"
        } else {
            "casting a raw pointer to a C function pointer"
        };
        ctx.err(SemanticError::raw_ptr_op_outside_unsafe(what, span));
    }
    Some(ctx.make_expr(
        span,
        to.clone(),
        HirExprKind::Cast(HirCastExpr {
            signedness: ScalarSignedness::default(),
            expr: Box::new(source.clone()),
            to: to.clone(),
            kind: CastKind::PtrToFn,
            narrowing_fit: Default::default(),
        }),
    ))
}
