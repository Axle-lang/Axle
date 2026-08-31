//! `?.` safe-navigation null-guard — the single desugar shared by
//! `object?.method(args)` and `object?.property`.
//!
//! Both forms evaluate the receiver exactly once and yield `null` when it is
//! null, otherwise the resolved member. This module owns that null-guard
//! ternary so the method-call and property paths cannot drift:
//!
//! ```text
//! { let recv = object;
//!   (recv == null) ? null : <member(recv)> }
//! ```
//!
//! The result type is the member's type made nullable (`R | null`), pointer-
//! shaped and value-primitive `R` alike — the latter materialised as the
//! tagged `{ i1, R }` struct by the ternary-branch nullable coercion in
//! `expr::diamond`. No new HIR variant / codegen path: it reuses the nullable
//! ternary and whatever the member-builder resolves against the temp.

use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::leaves::literals;
use crate::hir_builder::scope::{Symbol, SymbolKind};
use axle_common::lang::Mutability;
use axle_diagnostics::Span;
use axle_hir::{
    CmpOp, HirBlock, HirCmpBinary, HirConditional, HirExpr, HirExprKind, HirStmt, HirStmtKind,
    HirType, HirVariableDecl, LocalId,
};

/// The single-evaluation temp bound to a safe-navigation receiver: its id, its
/// in-scope name, and the receiver's (nullable) type. Handed to the
/// member-builder so it can read the receiver back exactly once — by name for
/// method dispatch (which re-resolves and peels the nullable itself), or as a
/// typed `Local` read for property lowering (the else-branch is proven
/// non-null, so it reads `ty.peel_nullable()`).
pub(crate) struct SafeNavRecv {
    pub tmp: LocalId,
    pub name: String,
    pub ty: HirType,
}

/// Bind `recv` to a single-evaluation temp and wrap `build_member` in the
/// null-guard ternary. `build_member` produces the non-null branch (the
/// resolved method call or property); its type, made nullable, is the result.
/// Returns an error node when `build_member` fails (its type is `Error`).
pub(crate) fn guard_null<F>(
    ctx: &mut LowerCtx,
    recv: HirExpr,
    span: Span,
    build_member: F,
) -> HirExpr
where
    F: FnOnce(&mut LowerCtx, &SafeNavRecv) -> HirExpr,
{
    let recv_ty = recv.ty.clone();
    // What the *name* denotes inside the member builder. The builder runs
    // only in the else-branch, where the temp is proven non-null, so the
    // name is typed by the payload — the same narrowing the property path
    // performs when it reads the temp as a typed `Local`.
    //
    // The storage keeps the nullable type: the slot really can hold null,
    // and the null test below reads it. Only the *name* narrows, and the
    // test does not go through the name — it is built here from a typed
    // `Local(tmp)`, so nothing downstream can observe the two disagreeing.
    //
    // Without this, `?.` worked on a primitive receiver and nowhere else:
    // the primitive branch of `method_call` relabels its receiver with the
    // peeled type on its own, and the class and trait branches do not.
    let member_ty = recv_ty.peel_nullable();

    // Bind the receiver to a unique temp — read once for the null test and once
    // as the member receiver, but evaluated a single time.
    let tmp = ctx.alloc_local_id();
    let name = format!("safe$recv${}", tmp.0);
    ctx.push_local(tmp, &name, recv_ty.clone(), span);
    ctx.fn_ctx.scope.declare(
        name.clone(),
        Symbol {
            kind: SymbolKind::Local(tmp),
            ty: member_ty.clone(),
            mutability: Mutability::Mutable,
        },
    );
    let tmp_decl = HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: tmp,
            name: name.clone(),
            ty: recv_ty.clone(),
            init: Some(recv),
            mutability: Mutability::Mutable,
        }),
        span,
    );

    let binding = SafeNavRecv {
        tmp,
        name,
        ty: recv_ty.clone(),
    };
    let member = build_member(ctx, &binding);
    if matches!(member.ty, HirType::Error) {
        return ctx.make_error(span, HirType::Unit);
    }
    let result_ty = match &member.ty {
        HirType::Nullable(_) => member.ty.clone(),
        other => HirType::Nullable(Box::new(other.clone())),
    };

    // cond: recv == null
    let recv_read = ctx.make_expr(span, recv_ty, HirExprKind::Local(tmp));
    let null_lit = literals::null_literal(ctx, span);
    let cond = ctx.make_expr(
        span,
        HirType::Bool,
        HirExprKind::CmpBinary(HirCmpBinary {
            signedness: axle_hir::ScalarSignedness::default(),
            op: CmpOp::Eq,
            lhs: Box::new(recv_read),
            rhs: Box::new(null_lit),
            // Inert for the pointer/null compare path codegen takes here.
            unified_ty: HirType::Bool,
        }),
    );
    let then_e = literals::null_literal(ctx, span);
    let ternary = ctx.make_expr(
        span,
        result_ty.clone(),
        HirExprKind::Ternary(HirConditional {
            cond: Box::new(cond),
            then_expr: Box::new(then_e),
            else_expr: Box::new(member),
        }),
    );
    ctx.make_expr(
        span,
        result_ty,
        HirExprKind::Block(Box::new(HirBlock::with_result(
            vec![tmp_decl],
            ternary,
            span,
        ))),
    )
}
