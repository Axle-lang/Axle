//! Deciding whether two adjacent statements are one lookup-then-update.
//!
//! Every clause below answers *no* by default. The rewrite it guards replaces a
//! pair of calls with four others, and a wrong recognition changes what a
//! program computes — so a shape this file does not positively recognise is left
//! exactly as it was, which costs a probe and nothing else.

use axle_hir_core::ids::{LocalId, TypeId};
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::MapUpsertOps;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::stmt::{HirStmt, HirStmtKind};

use super::inert;
use super::roles::UpsertOps;

/// One recognised pair, with everything the rewrite needs read out of it.
pub(super) struct Upsert<'a> {
    /// The container whose methods the rewrite emits.
    pub(super) class: TypeId,
    /// That container's five declared method slots.
    pub(super) ops: MapUpsertOps,
    /// The receiver expression, cloned per emitted call.
    pub(super) receiver: &'a HirExpr,
    /// The key expression, cloned per emitted call.
    pub(super) key: &'a HirExpr,
    /// The lookup's third argument — the value it answers on a miss.
    pub(super) default: &'a HirExpr,
    /// The local the looked-up value was bound to. Kept, so every later use of
    /// it keeps working without this pass knowing where they are.
    pub(super) bound: LocalId,
    /// That binding's name, carried onto the re-emitted declaration.
    pub(super) bound_name: &'a str,
    /// The binding's declared type — the map's value type.
    pub(super) value_ty: &'a HirType,
    /// The value the update was handed, which reads `bound`.
    pub(super) updated: &'a HirExpr,
    /// Index of the update statement. The statements between it and the lookup
    /// are inert ([`super::inert`]) and are re-emitted where they were.
    pub(super) update_at: usize,
}

/// The pair `stmts[i]` opens, if it opens one.
///
/// The update need not be the next statement: everything between the two must
/// merely be [inert](super::inert) — mentioning neither the receiver nor the
/// key, and unable to transfer control. That is what admits the shape the pass
/// was written for, where a branch on the looked-up value sits in between.
pub(super) fn at<'a>(ops: &UpsertOps, stmts: &'a [HirStmt], i: usize) -> Option<Upsert<'a>> {
    let HirStmtKind::VariableDecl(decl) = &stmts.get(i)?.kind else {
        return None;
    };
    let lookup = as_call(decl.init.as_ref()?)?;
    let (class, lookup_slot) = lookup.target.as_method()?;
    let ops = *ops.get(&class)?;
    if lookup_slot != ops.lookup {
        return None;
    }

    // The declared shape of a lookup: `(self, key, default)`. A method claiming
    // the role without the arity it implies is one this pass cannot call.
    let [recv, key, default] = &lookup.args[..] else {
        return None;
    };
    // Both named by a bare local, because the rewrite emits each of them more
    // than once: an expression would be re-evaluated, which may not be free of
    // effects and may not even yield the same value twice.
    let (HirExprKind::Local(map), HirExprKind::Local(key_local)) = (&recv.kind, &key.kind) else {
        return None;
    };

    // The updated value is bound to a temporary and handed to whichever arm
    // runs. For a scalar that is a copy and the arms are interchangeable; for an
    // owning value it is one binding consumed on two exclusive paths — an
    // ownership question this pass has no reason to open. Restricted to scalars.
    if !decl.ty.is_value_primitive() {
        return None;
    }

    // The default becomes an argument evaluated after the probe rather than
    // before it. Only a value that cannot notice the move may move.
    if !is_pure(default) {
        return None;
    }

    // Walk forward to the update, through inert statements only. The first
    // statement that is neither ends the search: past it the slot could be
    // stale, and this pass does not reason about which.
    for (update_at, stmt) in stmts.iter().enumerate().skip(i + 1) {
        if let Some(updated) = update_of(stmt, &ops, class, *map, *key_local) {
            // The update expression is emitted inside the fused form, where the
            // container has already been probed and the key is re-read for the
            // miss arm. A read of the container there observes it after the probe;
            // a *write* to the container or to the key rebinds the name the miss
            // arm emits, so the insertion would land somewhere the source never
            // named.
            if mentions_local(updated, *map)
                || assigns_local(updated, *map)
                || assigns_local(updated, *key_local)
            {
                return None;
            }
            // And it is computed there with the slot already taken, so a call
            // inside it runs while the slot is carried.
            if !inert::computes_in_place(updated) {
                return None;
            }
            return Some(Upsert {
                class,
                ops,
                receiver: recv,
                key,
                default,
                bound: decl.local,
                bound_name: &decl.name,
                value_ty: &decl.ty,
                updated,
                update_at,
            });
        }
        if !inert::between(stmt, *map, *key_local) {
            return None;
        }
    }
    None
}

/// The value `stmt` inserts, when `stmt` is this container's insert on the same
/// receiver and the same key.
fn update_of<'a>(
    stmt: &'a HirStmt,
    ops: &MapUpsertOps,
    class: TypeId,
    map: LocalId,
    key: LocalId,
) -> Option<&'a HirExpr> {
    let HirStmtKind::Expression(expr) = &stmt.kind else {
        return None;
    };
    let update = as_call(expr)?;
    let (update_class, update_slot) = update.target.as_method()?;
    if update_class != class || update_slot != ops.update {
        return None;
    }
    // The declared shape of an insert: `(self, key, value)`.
    let [recv, key_arg, updated] = &update.args[..] else {
        return None;
    };
    if !names_local(recv, map) || !names_local(key_arg, key) {
        return None;
    }
    Some(updated)
}

/// The `HirCallExpr` an expression is, if it is a call at all.
fn as_call(expr: &HirExpr) -> Option<&axle_hir::expr::HirCallExpr> {
    match &expr.kind {
        HirExprKind::Call(c) => Some(c),
        _ => None,
    }
}

/// Whether `expr` is exactly a read of `local`.
fn names_local(expr: &HirExpr, local: LocalId) -> bool {
    matches!(expr.kind, HirExprKind::Local(id) if id == local)
}

/// Whether re-ordering `expr` past a probe can be noticed: a literal or a bare
/// binding cannot, anything else is assumed to.
///
/// A cast is transparent here — it computes from its operand and reads nothing
/// else — and it is not a corner case: a `0` written where a `V` is expected
/// reaches this pass as `0 as i64`, so a rule that stopped at the literal would
/// refuse the very shape the idiom is written in.
fn is_pure(expr: &HirExpr) -> bool {
    match &expr.kind {
        HirExprKind::IntLiteral(_)
        | HirExprKind::FloatLiteral(_)
        | HirExprKind::BoolLiteral(_)
        | HirExprKind::CharLiteral(_)
        | HirExprKind::NullLiteral
        | HirExprKind::Local(_)
        | HirExprKind::Param(_) => true,
        HirExprKind::Cast(c) => is_pure(&c.expr),
        _ => false,
    }
}

/// Whether `expr` reads `local` anywhere inside it.
fn mentions_local(expr: &HirExpr, local: LocalId) -> bool {
    use axle_hir::visitor::{walk_hir_expr, HirVisit};

    struct Scan {
        want: LocalId,
        found: bool,
    }
    impl HirVisit for Scan {
        fn visit_expr(&mut self, e: &HirExpr) {
            if matches!(e.kind, HirExprKind::Local(id) if id == self.want) {
                self.found = true;
            }
            walk_hir_expr(self, e);
        }
    }
    let mut scan = Scan {
        want: local,
        found: false,
    };
    scan.visit_expr(expr);
    scan.found
}

/// Whether `expr` **writes** `local` — the half a read walk cannot see.
///
/// An `Assign` / `Compound` / `IncDec` holds its destination in an
/// [`HirLValue`](axle_hir::expr::HirLValue), not a child expression, and the fused
/// form re-reads the key for the miss arm.
fn assigns_local(expr: &HirExpr, local: LocalId) -> bool {
    use axle_hir::expr::HirLValue;
    use axle_hir::visitor::{walk_hir_lvalue, HirVisit};

    struct Scan {
        want: LocalId,
        found: bool,
    }
    impl HirVisit for Scan {
        fn visit_lvalue(&mut self, lvalue: &HirLValue) {
            if matches!(lvalue, HirLValue::Local(id) if *id == self.want) {
                self.found = true;
            }
            if !self.found {
                walk_hir_lvalue(self, lvalue);
            }
        }
    }
    let mut scan = Scan {
        want: local,
        found: false,
    };
    scan.visit_expr(expr);
    scan.found
}
