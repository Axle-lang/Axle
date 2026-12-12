//! `share`, `unshare`, `downgrade`, `upgrade` — the ownership transitions of a
//! `Shared<T>`, written as verbs.
//!
//! Entry: the verb's operand as the AST holds it. Exit: the HIR node that
//! names the transition (`ShareOwned`, `SharedAlloc`, `TryUnwrapShared`,
//! `Downgrade`, `UpgradeWeak`), so codegen reads the same nodes and no pass
//! downstream learns a new one. This module only chooses the node; the checks on
//! the operand (a class payload, a handle class, an array that must be born
//! shared) stay in
//! [`shared_call`](crate::hir_builder::expr::dispatch::calls::shared_call) and
//! [`weak_call`](crate::hir_builder::expr::dispatch::calls::weak_call).

use axle_diagnostics::Span;

use axle_ast::expression::{Expression as AstExpression, ExpressionKind};
use axle_hir::expr::HirExpr;

use super::allocation;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::dispatch::calls::{shared_call, weak_call};

/// The transitions that read a handle rather than make one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Transition {
    /// `unshare s` — `Shared<T>` to `T | null`, consuming `s`.
    Unshare,
    /// `downgrade s` — `Shared<T>` to `Weak<T>`; `s` stays live.
    Downgrade,
    /// `upgrade w` — `Weak<T>` to `Shared<T> | null`; `w` stays live.
    Upgrade,
}

/// `share operand`.
///
/// `share new C(…)` is the shared allocation itself: one block, no copy of the
/// object into it. Any other operand moves an owned value into a shared block.
pub(crate) fn share(ctx: &mut LowerCtx, operand: &AstExpression, span: Span) -> HirExpr {
    if let ExpressionKind::New {
        class_name,
        args,
        generic_args,
    } = &operand.kind
    {
        return allocation::new_expr(
            ctx,
            class_name,
            args,
            generic_args,
            allocation::AllocShape::Shared,
            span,
        );
    }
    shared_call::share(ctx, operand, span)
}

/// `unshare` / `downgrade` / `upgrade` of `operand`.
pub(crate) fn transition(
    ctx: &mut LowerCtx,
    verb: Transition,
    operand: &AstExpression,
    span: Span,
) -> HirExpr {
    match verb {
        Transition::Unshare => shared_call::unshare(ctx, operand, span),
        Transition::Downgrade => shared_call::downgrade(ctx, operand, span),
        Transition::Upgrade => weak_call::upgrade(ctx, operand, span),
    }
}
