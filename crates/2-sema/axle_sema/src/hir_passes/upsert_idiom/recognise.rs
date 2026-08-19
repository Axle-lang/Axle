//! Deciding whether two adjacent statements are one lookup-then-update.
//!
//! Every clause below answers *no* by default. The rewrite it guards replaces a
//! pair of calls with four others, and a wrong recognition changes what a
//! program computes — so a shape this file does not positively recognise is left
//! exactly as it was, which costs a probe and nothing else.

use super::roles::UpsertOps;
use axle_hir::{
    HirCallTarget, HirExpr, HirExprKind, HirStmt, HirStmtKind, HirType, LocalId, MapUpsertOps,
    MethodId, TypeId,
};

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
    let (class, lookup_slot) = method_of(&lookup.target)?;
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
    // runs. For a scalar that is a copy and the two arms are interchangeable;
    // for an owning value it would be one binding consumed on two exclusive
    // paths, which is a question about ownership this pass has no reason to
    // open. Restricted to scalars, and the counting idiom it targets is one.
    if !is_scalar(&decl.ty) {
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
            // container has already been probed. If it reads the container, the
            // fusion would change what it observes.
            if mentions_local(updated, *map) {
                return None;
            }
            // And it is computed there with the slot already taken, so a call
            // inside it runs while the slot is carried.
            if !super::inert::computes_in_place(updated) {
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
        if !super::inert::between(stmt, *map, *key_local) {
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
    let (update_class, update_slot) = method_of(&update.target)?;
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
fn as_call(expr: &HirExpr) -> Option<&axle_hir::HirCallExpr> {
    match &expr.kind {
        HirExprKind::Call(c) => Some(c),
        _ => None,
    }
}

/// The `(class, slot)` a method call names.
///
/// Only [`HirCallTarget::Method`] answers: a trait dispatch names no single
/// body, and everything else is not a method at all.
fn method_of(target: &HirCallTarget) -> Option<(TypeId, MethodId)> {
    match target {
        HirCallTarget::Method { class, method } => Some((*class, *method)),
        _ => None,
    }
}

/// Whether `expr` is exactly a read of `local`.
fn names_local(expr: &HirExpr, local: LocalId) -> bool {
    matches!(expr.kind, HirExprKind::Local(id) if id == local)
}

/// Whether a value of this type is a plain copy — no owner, nothing to release.
fn is_scalar(ty: &HirType) -> bool {
    matches!(
        ty,
        HirType::I8
            | HirType::I16
            | HirType::I32
            | HirType::I64
            | HirType::U8
            | HirType::U16
            | HirType::U32
            | HirType::U64
            | HirType::F32
            | HirType::F64
            | HirType::Bool
            | HirType::Char
    )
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
