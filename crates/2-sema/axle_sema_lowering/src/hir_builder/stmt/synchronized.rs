//! `synchronized (lock) { … }` — the lock operand and the body are lowered
//! independently. The lock is a required expression, so the HIR node always
//! carries one and codegen needs no missing-lock branch.

use axle_diagnostics::Span;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::MonitorExclusion;

use axle_ast::expression::Expression as AstExpression;
use axle_ast::statement::Block as AstBlock;
use axle_hir::expr::HirExpr;
use axle_hir::stmt::{HirStmt, HirStmtKind, HirSynchronizedStmt};

use super::block;
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr;

pub(crate) fn synchronized(
    ctx: &mut LowerCtx,
    lock: &AstExpression,
    body: &AstBlock,
    span: Span,
) -> HirStmt {
    let lock_hir = expr::convert_expression(ctx, lock);
    check_lock_operand(ctx, &lock_hir, span);
    let body_hir = block::convert_as_statement(ctx, body);
    HirStmt::new(
        HirStmtKind::Synchronized(HirSynchronizedStmt {
            lock: lock_hir,
            body: body_hir,
            // Absorbed rather than restated: `monitor_exclusion` overwrites it,
            // and a literal here would freeze today's default against a later
            // one.
            exclusion: MonitorExclusion::default(),
        }),
        span,
    )
}

/// Refuses a lock operand that names no address.
///
/// The monitor is keyed on the address this operand names: codegen's
/// `as_ptr_or_spill` would spill a value with no address into a slot of its
/// own and take the block on that temporary, which excludes nothing while
/// reading as though it did.
///
/// Two shapes reach that dead end. A value with no address at all, such as an
/// integer, a `string` or an array slot. And a stdlib lock object, the trap
/// worth naming: its type *is* a reference, so the type check alone lets it
/// through, while the value it lowers to is the `i64` handle. That one keys on
/// the handle rather than on the lock the object's own `lock()` takes. An
/// operand that already failed to lower is reported where it failed.
fn check_lock_operand(ctx: &mut LowerCtx, lock: &HirExpr, span: Span) {
    if lock.is_recovery_placeholder() {
        return;
    }
    if is_stdlib_handle(&lock.ty, ctx)
        || is_value_type(&lock.ty, ctx)
        || !lock.ty.is_escapable_ref()
    {
        let found = ctx.pretty_type(&lock.ty);
        ctx.err(SemanticError::synchronized_operand_not_a_reference(
            &found, span,
        ));
    }
}

/// `true` when `ty` is a stdlib class whose value is an `i64` handle rather than
/// an address — `ReentrantLock`, `ReadWriteLock`, `Semaphore` and the rest.
///
/// Such a class's type is still `User(_)`, so [`HirType::is_escapable_ref`]
/// answers `true` for it and the type check alone would let it through: only
/// the program's handle-class set knows the value is not a pointer.
fn is_stdlib_handle(ty: &HirType, ctx: &LowerCtx) -> bool {
    let bare = match ty {
        HirType::Nullable(inner) => inner.as_ref(),
        other => other,
    };
    match bare {
        // A handle class's reference is still `User(_)`, but its value is the
        // `i64` handle, so the monitor would key on a temporary holding it.
        HirType::User(id) => ctx.program.stdlib_handle_classes.contains(id),
        _ => false,
    }
}

/// `true` when `ty` is a **value type** — a `struct` or an `enum` — whose value
/// is the aggregate itself rather than an address.
///
/// `is_escapable_ref` answers `true` for every `User(_)`, because it was written
/// for the parameter-ABI question ("may this reference outlive the call"), not
/// for "does this operand name a stable object". A value type is not an
/// address, so `synchronized (someStructValue)` would spill the aggregate into a
/// temporary and take the monitor on that — the very dead end this check
/// exists to refuse.
fn is_value_type(ty: &HirType, ctx: &LowerCtx) -> bool {
    let bare = match ty {
        HirType::Nullable(inner) => inner.as_ref(),
        other => other,
    };
    matches!(bare, HirType::User(id) if ctx.program.is_value_type(*id))
}

#[cfg(test)]
mod tests {
    use axle_common::NodeId;

    use axle_ast::expression::{Expression, ExpressionKind};

    use super::*;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    #[test]
    fn synchronized_carries_the_lock_expression() {
        let mut ctx = LowerCtx::new();
        let lock = Expression::new(ExpressionKind::IntLiteral(1), sp(), NodeId::new(0));
        let s = synchronized(&mut ctx, &lock, &AstBlock::empty(sp()), sp());
        let HirStmtKind::Synchronized(HirSynchronizedStmt { lock, .. }) = s.kind else {
            panic!("a `synchronized` lowering produces HirStmtKind::Synchronized");
        };
        assert!(matches!(
            lock.kind,
            axle_hir::expr::HirExprKind::IntLiteral(1)
        ));
    }
}
