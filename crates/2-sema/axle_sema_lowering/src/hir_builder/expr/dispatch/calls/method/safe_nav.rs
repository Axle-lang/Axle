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
//! A member that gives nothing, a `void` method, has no value to put beside `null`.
//! Its guard is a statement, `if (recv != null) { member(recv); }`, and the whole
//! expression is `void` as the call is.
//!
//! The result type is otherwise the member's type made nullable (`R | null`),
//! pointer-shaped and value-primitive `R` alike — the latter materialised as the
//! tagged `{ i1, R }` struct by the ternary-branch nullable coercion in
//! `expr::ctrl::ternary`. No new HIR variant / codegen path: it reuses the nullable
//! ternary and whatever the member-builder resolves against the temp, which
//! it reaches by the one reading [`SafeNavRecv`] offers.

use axle_common::lang::Mutability;
use axle_diagnostics::Span;
use axle_hir_core::ids::LocalId;
use axle_hir_core::ops::CmpOp;
use axle_hir_core::ty::HirType;

use axle_hir::expr::{Binding, HirExpr, HirExprKind};
use axle_hir::stmt::{HirBlock, HirIfStmt, HirStmt, HirStmtKind, HirVariableDecl};

use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::leaves::null_guard;
use crate::hir_builder::scope::{Symbol, SymbolKind};

/// The safe-navigation receiver, as the one thing a member-builder may do with
/// it: **read it by name**.
///
/// The temp is proven non-null for the duration of the build, so the name
/// comes back already unwrapped — the only reading that reaches past a tagged
/// nullable's present-flag (`sema/typing/nullable-narrowing.md`). Handing out
/// the `LocalId` and the declared type would let a builder rebuild the slot
/// without that unwrap, and answer wrongly rather than fault.
pub(crate) struct SafeNavRecv {
    pub name: String,
}

/// Bind `recv` to a fresh single-evaluation temp: its id, the declaration to
/// place ahead of the guard, and the name the member-builder reads it through.
///
/// The temp is declared at the receiver's own (nullable) type — the slot
/// really can hold null, and the guard's test reads it there.
fn bind_receiver(ctx: &mut LowerCtx, recv: HirExpr, span: Span) -> (LocalId, HirStmt, SafeNavRecv) {
    let ty = recv.ty.clone();
    let tmp = ctx.alloc_local_id();
    let name = format!("safe$recv${tmp}");
    ctx.push_local(tmp, &name, ty.clone(), span);
    ctx.fn_ctx.scope.declare(
        name.clone(),
        Symbol {
            kind: SymbolKind::Local(tmp),
            ty: ty.clone(),
            mutability: Mutability::Mutable,
        },
    );
    let decl = HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: tmp,
            name: name.clone(),
            ty,
            init: Some(recv),
            mutability: Mutability::Mutable,
        }),
        span,
    );
    (tmp, decl, SafeNavRecv { name })
}

/// The temp as its guard tests it: at its declared type, never through the name.
///
/// The name denotes the proven-non-null payload inside the guard, and the test is the one
/// place that has to see the slot as it is.
fn tested_receiver(ctx: &mut LowerCtx, tmp: LocalId, recv_ty: HirType, span: Span) -> HirExpr {
    ctx.make_expr(span, recv_ty, HirExprKind::Local(tmp))
}

/// `if (tmp != null) { member; }`: the guard of a member that gives nothing.
fn null_guard_statement(
    ctx: &mut LowerCtx,
    tmp: LocalId,
    recv_ty: HirType,
    member: HirExpr,
    span: Span,
) -> HirStmt {
    let tested = tested_receiver(ctx, tmp, recv_ty, span);
    let condition = null_guard::compared_to_null(ctx, CmpOp::NotEq, tested, span);
    let run_member = HirStmt::new(HirStmtKind::Expression(member), span);
    HirStmt::new(
        HirStmtKind::If(HirIfStmt {
            condition,
            then_block: HirBlock::new(vec![run_member], span),
            else_arm: None,
        }),
        span,
    )
}

/// Bind `recv` to a single-evaluation temp and guard `build_member` with a null
/// test: a ternary for a member that has a value, a statement for one that has
/// none. `build_member` produces the guarded member, the resolved method call or
/// property; its type made nullable is the result, or `void` when it is `void`.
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
    let (tmp, tmp_decl, binding) = bind_receiver(ctx, recv, span);
    // The member is built only on the branch where the temp is non-null, which
    // is a *proof* and is recorded as one — see `with_proven_non_null`.
    let member = ctx.with_proven_non_null(Binding::Local(tmp), |ctx| build_member(ctx, &binding));
    if matches!(member.ty, HirType::Error) {
        return ctx.make_error(span, HirType::Error);
    }
    let (ty, guarded) = match member.ty {
        HirType::Unit => {
            let guard = null_guard_statement(ctx, tmp, recv_ty, member, span);
            (HirType::Unit, HirBlock::new(vec![tmp_decl, guard], span))
        }
        _ => {
            let ty = member.ty.clone().or_null();
            let tested = tested_receiver(ctx, tmp, recv_ty, span);
            let guarded = null_guard::null_or(ctx, tested, member, ty.clone(), span);
            (ty, HirBlock::with_result(vec![tmp_decl], guarded, span))
        }
    };
    ctx.make_expr(span, ty, HirExprKind::Block(Box::new(guarded)))
}
