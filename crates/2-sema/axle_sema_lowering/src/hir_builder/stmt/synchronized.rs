//! `synchronized (lock) { … }` — the lock operand and the body are lowered
//! independently. The lock is a required expression, so the HIR node always
//! carries one and codegen needs no missing-lock branch.
//!
//! Exit: the lock of the node is a binding or a field read off one. An operand that
//! computes its object is named ahead of the block, so what it makes on the way is
//! released as in any `let`:
//!
//! ```text
//!  synchronized (pick(m, new Node())) { … }
//!       ▼
//!  { let __lock = pick(m, new Node()); synchronized (__lock) { … } }
//! ```

use axle_common::lang::Mutability;
use axle_diagnostics::Span;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::MonitorExclusion;

use axle_ast::expression::Expression as AstExpression;
use axle_ast::statement::Block as AstBlock;
use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind, HirSynchronizedStmt, HirVariableDecl};

use super::block;
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr;

/// The variable that holds a lock the operand computes.
const LOCK_TMP_NAME: &str = "__lock";

pub(crate) fn synchronized(
    ctx: &mut LowerCtx,
    lock: &AstExpression,
    body: &AstBlock,
    span: Span,
) -> HirStmt {
    let lock_hir = expr::convert_expression(ctx, lock);
    check_lock_operand(ctx, &lock_hir, span);
    let body_hir = block::convert_as_statement(ctx, body);
    if lock_hir.is_binding_place() || lock_hir.is_recovery_placeholder() {
        return locked(lock_hir, body_hir, span);
    }
    let (named, lock) = name_the_lock(ctx, lock_hir);
    let block = HirBlock::new(vec![named, locked(lock, body_hir, span)], span);
    HirStmt::new(HirStmtKind::Block(block), span)
}

/// The declaration that keeps `lock`, and the read that names it.
fn name_the_lock(ctx: &mut LowerCtx, lock: HirExpr) -> (HirStmt, HirExpr) {
    let span = lock.span;
    let ty = lock.ty.clone();
    let local = ctx.alloc_local_id();
    ctx.push_local(local, LOCK_TMP_NAME, ty.clone(), span);
    let declared = HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local,
            name: LOCK_TMP_NAME.to_string(),
            ty: ty.clone(),
            init: Some(lock),
            mutability: Mutability::Immutable,
        }),
        span,
    );
    let read = ctx.make_expr(span, ty, HirExprKind::Local(local));
    (declared, read)
}

fn locked(lock: HirExpr, body: HirBlock, span: Span) -> HirStmt {
    HirStmt::new(
        HirStmtKind::Synchronized(HirSynchronizedStmt {
            lock,
            body,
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
        || ctx.program.is_bare_value_type(&lock.ty)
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

#[cfg(test)]
mod tests {
    use axle_common::NodeId;

    use axle_ast::expression::{Expression, ExpressionKind};

    use super::*;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    #[test]
    fn test_synchronized_computed_lock_is_named_ahead_of_the_block() {
        let mut ctx = LowerCtx::new();
        let lock = Expression::new(ExpressionKind::IntLiteral(1), sp(), NodeId::new(0));
        let lowered = synchronized(&mut ctx, &lock, &AstBlock::empty(sp()), sp());

        let HirStmtKind::Block(block) = lowered.kind else {
            panic!("a computed lock gives a block");
        };
        let [declared, locked] = block.stmts.as_slice() else {
            panic!("the block declares the lock, then takes it");
        };
        let HirStmtKind::VariableDecl(decl) = &declared.kind else {
            panic!("the lock is declared first");
        };
        let HirStmtKind::Synchronized(HirSynchronizedStmt { lock, .. }) = &locked.kind else {
            panic!("the lock is taken second");
        };
        assert_eq!(lock.reads_local(), Some(decl.local));
    }
}
