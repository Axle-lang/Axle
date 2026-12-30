//! Which statements may sit between a lookup and its update.
//!
//! The rewrite carries a slot from the probe to the write, so anything between
//! the two that could **grow the container** invalidates it — and anything that
//! could reassign the receiver or the key would make the write address a
//! different container or a different entry.
//!
//! Both are ruled out by one positively-recognised shape: a statement is inert
//! when it mentions neither the receiver nor the key **and** contains nothing
//! that can transfer control. No call runs, so no mutator runs — including one
//! reached through an alias this pass never sees, which is what makes the rule
//! sound without an alias analysis. Everything not on the allowlist below is
//! refused, so a new HIR variant costs a fusion rather than a miscompile.
//!
//! Adjacency alone would have been simpler, and wrong for the case that
//! motivated the pass: `word_freq_topk` writes an `if (c == 0) { … }` between
//! its `getOrDefault` and its `put`, and the two statements in that arm touch
//! neither the map nor the key.

use axle_hir_core::ids::LocalId;

use axle_hir::expr::{HirExpr, HirExprKind, HirLValue};
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};

/// Whether `stmt` may sit between the pair without changing what the fused form
/// computes.
pub(super) fn between(stmt: &HirStmt, receiver: LocalId, key: LocalId) -> bool {
    let mut scan = Scan {
        receiver,
        key,
        inert: true,
    };
    scan.visit_stmt(stmt);
    scan.inert
}

/// Clears [`Self::inert`] on the first thing it cannot vouch for, and keeps
/// walking — the answer is a conjunction, so an early exit would only save a
/// traversal of a statement that is already refused.
struct Scan {
    receiver: LocalId,
    key: LocalId,
    inert: bool,
}

impl HirVisit for Scan {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        // Declarations, expression statements and `if`s: shapes that compute
        // and branch. Every other kind — a loop, a `return`, a `throw`, a `try`,
        // a `free`, a `defer` — is refused rather than reasoned about; none
        // appears between a lookup and its update in the idiom this pass
        // targets.
        match &stmt.kind {
            HirStmtKind::VariableDecl(_) | HirStmtKind::Expression(_) | HirStmtKind::If(_) => {}
            _ => self.inert = false,
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if !allowed(&expr.kind) || mentions(&expr.kind, self.receiver, self.key) {
            self.inert = false;
        }
        walk_hir_expr(self, expr);
    }
}

/// Whether `expr` may be evaluated with a slot already taken.
///
/// Asked of the update value, which the fused form computes after the probe. A
/// call there runs while the slot is carried and can reach the container through
/// an alias this pass never sees — the same hazard as a call *between* the two
/// statements, at a position the statement scan does not cover. Whether the
/// update may *read* the receiver is a different question, and
/// [`super::recognise`] asks it separately.
pub(super) fn computes_in_place(expr: &HirExpr) -> bool {
    let mut scan = CallFree { ok: true };
    scan.visit_expr(expr);
    scan.ok
}

/// Clears [`Self::ok`] on the first shape that could transfer control.
struct CallFree {
    ok: bool,
}

impl HirVisit for CallFree {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if !allowed(&expr.kind) {
            self.ok = false;
        }
        walk_hir_expr(self, expr);
    }
}

/// Whether an expression shape computes without transferring control.
///
/// A positive list: every allocation, call, `await`, closure and string
/// operation is absent from it, so each is refused. A variant added to
/// `HirExprKind` later is refused too, which is the direction that costs a
/// fusion instead of a stale slot.
fn allowed(kind: &HirExprKind) -> bool {
    matches!(
        kind,
        HirExprKind::IntLiteral(_)
            | HirExprKind::FloatLiteral(_)
            | HirExprKind::BoolLiteral(_)
            | HirExprKind::CharLiteral(_)
            | HirExprKind::NullLiteral
            | HirExprKind::Local(_)
            | HirExprKind::Param(_)
            | HirExprKind::SelfExpr
            | HirExprKind::Field(_)
            | HirExprKind::Index(_)
            | HirExprKind::ArrayLen(_)
            | HirExprKind::Cast(_)
            | HirExprKind::Unary(_)
            | HirExprKind::ArithBinary(_)
            | HirExprKind::CmpBinary(_)
            | HirExprKind::LogicBinary(_)
            | HirExprKind::BitBinary(_)
            | HirExprKind::Assign(_)
            | HirExprKind::Compound(_)
    )
}

/// Whether this node names the receiver or the key — as a read, or as the
/// target of a write.
///
/// The write side is what the read side cannot see: an `Assign` holds its target
/// in a [`HirLValue`], not in a child expression, so a walk that only looked at
/// `HirExprKind::Local` would miss `m = other;` sitting between the two.
fn mentions(kind: &HirExprKind, receiver: LocalId, key: LocalId) -> bool {
    let is_watched = |id: LocalId| id == receiver || id == key;
    match kind {
        HirExprKind::Local(id) => is_watched(*id),
        HirExprKind::Assign(a) => target_is_watched(&a.target, is_watched),
        HirExprKind::Compound(c) => target_is_watched(&c.target, is_watched),
        _ => false,
    }
}

/// Whether an assignment target is one of the two locals. Only a bare local
/// target can be one of them; a field or element write addresses storage
/// reached *through* an expression, and that expression is walked like any
/// other.
fn target_is_watched(target: &HirLValue, is_watched: impl Fn(LocalId) -> bool) -> bool {
    match target {
        HirLValue::Local(id) => is_watched(*id),
        HirLValue::Param(_)
        | HirLValue::Field { .. }
        | HirLValue::Index { .. }
        | HirLValue::Deref(_)
        | HirLValue::Error => false,
    }
}

#[cfg(test)]
mod tests {
    use axle_common::Mutability;
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{FunctionId, HirNodeId, StringId, TypeId};
    use axle_hir_core::ops::{ArithOp, CompoundOp, UnaryOp};
    use axle_hir_core::positions::FieldIndex;
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::AccessBytes;

    use axle_hir::expr::HirCallTarget;
    use axle_hir::stmt::HirBlock;

    use super::*;

    /// The two locals the pair is about. Anything naming either of them is not
    /// inert, whatever else it does.
    const RECV: u32 = 0;
    const KEY: u32 = 1;

    fn sp() -> Span {
        Span::dummy()
    }

    fn ex(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), sp(), HirType::I64, kind)
    }

    fn local(id: u32) -> HirExpr {
        ex(HirExprKind::Local(LocalId::new(id)))
    }

    fn stmt(e: HirExpr) -> HirStmt {
        HirStmt::new(HirStmtKind::Expression(e), sp())
    }

    /// Whether this statement may sit between the lookup and its update.
    fn inert(st: HirStmt) -> bool {
        between(&st, LocalId::new(RECV), LocalId::new(KEY))
    }

    /// Whether this expression may be the update value, computed with the slot
    /// already taken.
    fn in_place(e: HirExpr) -> bool {
        computes_in_place(&e)
    }

    fn assign_to(target: HirLValue, value: HirExpr) -> HirExpr {
        ex(HirExprKind::Assign(axle_hir::expr::HirAssignExpr {
            target,
            value: Box::new(value),
        }))
    }

    fn call() -> HirExpr {
        ex(HirExprKind::Call(axle_hir::expr::HirCallExpr {
            target: HirCallTarget::Function(FunctionId::new(3)),
            args: vec![],
            callee_span: sp(),
            effect: Default::default(),
        }))
    }

    // ── the control ─────────────────────────────────────────────────────────

    /// Arithmetic over an untouched local: the shape the pass exists to let
    /// through. Every refusal below is a departure from this.
    #[test]
    fn test_inert_arithmetic_on_an_unrelated_local_is_inert() {
        assert!(inert(stmt(local(9))));
    }

    /// The three statement kinds that compute and branch.
    #[test]
    fn test_inert_admits_declarations_expressions_and_ifs() {
        let decl = HirStmt::new(
            HirStmtKind::VariableDecl(axle_hir::stmt::HirVariableDecl {
                local: LocalId::new(9),
                name: "t".into(),
                ty: HirType::I64,
                init: Some(local(8)),
                mutability: Mutability::Mutable,
            }),
            sp(),
        );
        assert!(inert(decl));
        assert!(inert(stmt(local(9))));
        assert!(inert(HirStmt::new(
            HirStmtKind::If(axle_hir::stmt::HirIfStmt {
                condition: ex(HirExprKind::BoolLiteral(true)),
                then_block: HirBlock::new(vec![stmt(local(9))], sp()),
                else_arm: None,
            }),
            sp()
        )));
    }

    // ── what names the pair ─────────────────────────────────────────────────

    /// Reading the receiver is enough: a read is indistinguishable from the
    /// receiver of a mutation this walk cannot see.
    #[test]
    fn test_inert_refuses_a_read_of_the_receiver() {
        assert!(!inert(stmt(local(RECV))));
    }

    /// And of the key: the write would land under a key the probe never saw.
    #[test]
    fn test_inert_refuses_a_read_of_the_key() {
        assert!(!inert(stmt(local(KEY))));
    }

    /// Buried inside an expression, not only at the top.
    #[test]
    fn test_inert_refuses_the_receiver_nested_in_an_expression() {
        let nested = ex(HirExprKind::Unary(axle_hir::expr::HirUnaryExpr {
            exactness: Default::default(),
            op: UnaryOp::Neg,
            operand: Box::new(local(RECV)),
        }));
        assert!(!inert(stmt(nested)));
    }

    /// Buried inside a branch arm.
    #[test]
    fn test_inert_refuses_the_receiver_inside_an_if_arm() {
        let branch = HirStmt::new(
            HirStmtKind::If(axle_hir::stmt::HirIfStmt {
                condition: ex(HirExprKind::BoolLiteral(true)),
                then_block: HirBlock::new(vec![stmt(local(RECV))], sp()),
                else_arm: None,
            }),
            sp(),
        );
        assert!(!inert(branch));
    }

    /// **The write side the read side cannot see.** `m = other;` holds its
    /// target in an `HirLValue`, not in a child expression, so a walk that only
    /// looked at `HirExprKind::Local` would miss it.
    #[test]
    fn test_inert_refuses_an_assignment_to_the_receiver() {
        assert!(!inert(stmt(assign_to(
            HirLValue::Local(LocalId::new(RECV)),
            local(9)
        ))));
    }

    #[test]
    fn test_inert_refuses_an_assignment_to_the_key() {
        assert!(!inert(stmt(assign_to(
            HirLValue::Local(LocalId::new(KEY)),
            local(9)
        ))));
    }

    /// A compound assignment holds its target the same way.
    #[test]
    fn test_inert_refuses_a_compound_assignment_to_the_receiver() {
        let c = ex(HirExprKind::Compound(axle_hir::expr::HirCompoundExpr {
            exactness: Default::default(),
            op: CompoundOp::Arith(ArithOp::Add),
            target: HirLValue::Local(LocalId::new(RECV)),
            value: Box::new(local(9)),
        }));
        assert!(!inert(stmt(c)));
    }

    /// Assigning to an *unrelated* local is fine — the refusal above is about
    /// which local, not about assignment.
    #[test]
    fn test_inert_admits_an_assignment_to_another_local() {
        assert!(inert(stmt(assign_to(
            HirLValue::Local(LocalId::new(9)),
            local(8)
        ))));
    }

    /// A field write *through* the receiver reaches it as a child expression,
    /// so the ordinary walk catches it.
    #[test]
    fn test_inert_refuses_a_field_write_through_the_receiver() {
        let target = HirLValue::Field {
            receiver: Box::new(local(RECV)),
            index: FieldIndex::new(0),
            origin: TypeId::new(1),
            bytes: AccessBytes::default(),
        };
        assert!(!inert(stmt(assign_to(target, local(9)))));
    }

    // ── what can transfer control ───────────────────────────────────────────

    /// A call may reach the container through an alias this pass never sees,
    /// which is what makes the rule sound without an alias analysis.
    #[test]
    fn test_inert_refuses_any_call_however_unrelated() {
        assert!(!inert(stmt(call())));
    }

    /// Allocation, `await`, a closure, a string operation: each absent from the
    /// allowlist, each refused.
    #[test]
    fn test_inert_refuses_allocation_and_string_work() {
        assert!(!inert(stmt(ex(HirExprKind::StringConcat {
            parts: vec![local(9)],
        }))));
        assert!(!inert(stmt(ex(HirExprKind::StringLiteral(StringId::new(
            0
        ))))));
    }

    /// A loop is not on the allowlist: its body could hold anything, and the
    /// idiom never puts one here.
    #[test]
    fn test_inert_refuses_a_loop() {
        let w = HirStmt::new(
            HirStmtKind::While(axle_hir::stmt::HirWhileStmt {
                condition: ex(HirExprKind::BoolLiteral(true)),
                body: HirBlock::new(Vec::new(), sp()),
                bounds_prechecks: Vec::new(),
                meta: Default::default(),
            }),
            sp(),
        );
        assert!(!inert(w));
    }

    /// A `return` leaves; a `break` and a `continue` jump.
    #[test]
    fn test_inert_refuses_control_transfer() {
        assert!(!inert(HirStmt::new(
            HirStmtKind::Return(Some(local(9))),
            sp()
        )));
        assert!(!inert(HirStmt::new(HirStmtKind::Break, sp())));
        assert!(!inert(HirStmt::new(HirStmtKind::Continue, sp())));
    }

    /// A teardown between the two would release what the slot addresses.
    #[test]
    fn test_inert_refuses_a_free() {
        assert!(!inert(HirStmt::new(HirStmtKind::Free(local(9)), sp())));
    }

    // ── the update expression, gated separately ─────────────────────────────

    /// The update is computed with the slot already taken, so the question is
    /// only whether it can transfer control — not whether it names the pair.
    #[test]
    fn test_computes_in_place_admits_arithmetic() {
        let sum = ex(HirExprKind::ArithBinary(axle_hir::expr::HirArithBinary {
            op: ArithOp::Add,
            lhs: Box::new(local(2)),
            rhs: Box::new(ex(HirExprKind::IntLiteral(1))),
            unified_ty: HirType::I64,
            signedness: Default::default(),
            div: None,
            exactness: Default::default(),
        }));
        assert!(in_place(sum));
    }

    /// A call there runs while the slot is carried, and can reach the probed
    /// container through an alias that names neither the receiver nor the key —
    /// which is why "does it mention the map" is not the question that settles
    /// it.
    #[test]
    fn test_computes_in_place_refuses_a_call() {
        assert!(!in_place(call()));
    }

    /// Nested one level down, not only at the top.
    #[test]
    fn test_computes_in_place_refuses_a_nested_call() {
        let sum = ex(HirExprKind::ArithBinary(axle_hir::expr::HirArithBinary {
            op: ArithOp::Add,
            lhs: Box::new(local(2)),
            rhs: Box::new(call()),
            unified_ty: HirType::I64,
            signedness: Default::default(),
            div: None,
            exactness: Default::default(),
        }));
        assert!(!in_place(sum));
    }

    /// An allocation in the update is refused for the same reason.
    #[test]
    fn test_computes_in_place_refuses_an_allocation() {
        assert!(!in_place(ex(HirExprKind::StringConcat {
            parts: vec![local(2)],
        })));
    }

    /// It says nothing about *which* locals are named — that is
    /// `recognise`'s separate question, and conflating the two would refuse the
    /// counting idiom itself.
    #[test]
    fn test_computes_in_place_does_not_care_which_local_is_read() {
        assert!(in_place(local(RECV)));
        assert!(in_place(local(KEY)));
    }
}
