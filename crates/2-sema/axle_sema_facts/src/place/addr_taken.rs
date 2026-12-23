//! Whole-function "address-taken binding" set — the conservative aliasing
//! floor the value optimisers (LICM, CSE) lean on.
//!
//! Pipeline role: a pure classifier over a function body, read by the value
//! movers to close an enclosing-scope aliasing hole.
//! `axle_hir::query::record_binding_write` already treats an `&x` *inside* the
//! scanned window as a write to `x`; but a value optimiser scans only a loop
//! body ([`super::licm`]) or a single block ([`super::cse`]). An `&x` taken in
//! an **enclosing** scope, paired with a `*p = …` store *inside* the scanned
//! window, is invisible to it — the deref store leaves the binding's own value
//! and is ignored, and the address-of sits out of frame — so the binding
//! wrongly reads as loop-invariant / block-stable and a stale value is hoisted
//! or CSE'd (a silent miscompile). This collector closes that hole: it gathers
//! every binding whose address is taken *anywhere* in the function, so a caller
//! that observes the scanned window writing memory can mark them all volatile.
//! The range-end pass reads it for the same hole: a loop end naming such a
//! binding is read once when the body stores through a pointer or calls.
//!
//! Entry invariant: the HIR is built. Exit invariant: none (pure read, no
//! mutation, no diagnostics).

use std::collections::HashSet;

use axle_hir_core::ids::{LocalId, ParamId};

use axle_hir::expr::{ExprWrite, HirExpr, RootBinding};
use axle_hir::query::BindingWrites;
use axle_hir::stmt::HirBlock;
use axle_hir::visitor::{walk_hir_expr, HirVisit};

/// The bindings whose address is taken somewhere in a function. A store
/// through the resulting pointer can change one without a syntactic
/// reassignment, so a value optimiser must treat these as volatile whenever
/// the window it scans writes memory.
#[derive(Default)]
pub struct AddressTaken {
    pub locals: HashSet<LocalId>,
    pub params: HashSet<ParamId>,
}

impl AddressTaken {
    /// `true` when nothing in the function is address-taken — the common
    /// case, letting a caller skip the poisoning entirely.
    pub fn is_empty(&self) -> bool {
        self.locals.is_empty() && self.params.is_empty()
    }

    /// Whether the function hands out `binding`'s address — a store channel a
    /// structural check cannot follow.
    pub fn holds(&self, binding: RootBinding) -> bool {
        match binding {
            RootBinding::Local(id) => self.locals.contains(&id),
            RootBinding::Param(id) => self.params.contains(&id),
        }
    }

    /// Whether `operand` can be evaluated after what the source runs behind it,
    /// whose stores are `later`, without the program seeing it: an inert value
    /// ([`HirExpr::is_inert_operand`]) that reads no name `later` writes and
    /// none a pointer reaches.
    pub fn moves_unseen(&self, operand: &HirExpr, later: &BindingWrites) -> bool {
        operand.is_inert_operand() && !self.is_read_by(operand) && !later.is_read_by(operand)
    }

    /// Whether evaluating `expr` reads the value of a binding of this set.
    pub fn is_read_by(&self, expr: &HirExpr) -> bool {
        !self.is_empty() && expr.reads_binding_where(|root| self.holds(root))
    }
}

/// Collect every binding whose address is taken (`&x` over a bare
/// `Local` / `Param` leaf) anywhere in `body`. Mirrors
/// `record_binding_write`'s own `AddrOf(Local)` criterion, widened to the
/// whole function and to `Param`: those are exactly the leaves a later store
/// through the pointer can mutate in place.
pub fn collect(body: &HirBlock) -> AddressTaken {
    let mut c = Collector {
        taken: AddressTaken::default(),
    };
    c.visit_block(body);
    c.taken
}

/// Only a bare name lands in the set: `&x.field` / `&arr[i]` hand out a pointer
/// into the pointee, and a store through it never reassigns the by-value scalar
/// the optimisers protect.
struct Collector {
    taken: AddressTaken,
}

impl HirVisit for Collector {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let Some(ExprWrite::AddrOf(operand)) = expr.kind.write() {
            match RootBinding::named_by(operand) {
                Some(RootBinding::Local(id)) => {
                    self.taken.locals.insert(id);
                }
                Some(RootBinding::Param(id)) => {
                    self.taken.params.insert(id);
                }
                None => {}
            }
        }
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::HirNodeId;
    use axle_hir_core::ty::HirType;

    use axle_hir::expr::HirExprKind;
    use axle_hir::stmt::{HirStmt, HirStmtKind};

    use super::*;

    fn expr(kind: HirExprKind, ty: HirType) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::new(0, 1), ty, kind)
    }

    fn addr_of(inner: HirExpr) -> HirExpr {
        let ty = HirType::HeapOwned(Box::new(inner.ty.clone()));
        expr(HirExprKind::AddrOf(Box::new(inner)), ty)
    }

    fn block(stmts: Vec<HirStmt>) -> HirBlock {
        HirBlock::new(stmts, Span::new(0, 1))
    }

    fn expr_stmt(e: HirExpr) -> HirStmt {
        HirStmt::new(HirStmtKind::Expression(e), Span::new(0, 1))
    }

    #[test]
    fn test_collect_records_address_taken_local() {
        let local = expr(HirExprKind::Local(LocalId::new(3)), HirType::I32);
        let b = block(vec![expr_stmt(addr_of(local))]);
        let taken = collect(&b);
        assert!(taken.locals.contains(&LocalId::new(3)));
    }

    #[test]
    fn test_collect_records_address_taken_param() {
        let param = expr(HirExprKind::Param(ParamId::new(2)), HirType::I32);
        let b = block(vec![expr_stmt(addr_of(param))]);
        let taken = collect(&b);
        assert!(taken.params.contains(&ParamId::new(2)));
    }

    #[test]
    fn test_is_read_by_reports_a_value_read_and_not_the_address() {
        let local = || expr(HirExprKind::Local(LocalId::new(3)), HirType::I32);
        let taken = collect(&block(vec![expr_stmt(addr_of(local()))]));
        assert!(taken.is_read_by(&local()));
        assert!(!taken.is_read_by(&addr_of(local())));
        let other = expr(HirExprKind::Local(LocalId::new(4)), HirType::I32);
        assert!(!taken.is_read_by(&other));
    }

    #[test]
    fn test_moves_unseen_refuses_a_name_a_pointer_reaches_and_a_memory_read() {
        let local = |id| expr(HirExprKind::Local(LocalId::new(id)), HirType::I32);
        let taken = collect(&block(vec![expr_stmt(addr_of(local(3)))]));
        let nothing = BindingWrites::default();
        assert!(!taken.moves_unseen(&local(3), &nothing));
        assert!(taken.moves_unseen(&addr_of(local(3)), &nothing));
        assert!(taken.moves_unseen(&local(4), &nothing));
        let through = expr(HirExprKind::Deref(Box::new(local(4))), HirType::I32);
        assert!(!taken.moves_unseen(&through, &nothing));
    }

    #[test]
    fn test_moves_unseen_refuses_a_name_a_later_operand_writes() {
        const WRITTEN: LocalId = LocalId::new(3);
        let read = |id| expr(HirExprKind::Local(id), HirType::I32);
        let later = BindingWrites {
            locals: HashSet::from([WRITTEN]),
            ..Default::default()
        };
        let taken = AddressTaken::default();
        assert!(!taken.moves_unseen(&read(WRITTEN), &later));
        assert!(taken.moves_unseen(&read(LocalId::new(4)), &later));
        assert!(taken.moves_unseen(&addr_of(read(WRITTEN)), &later));
    }

    #[test]
    fn test_collect_is_empty_without_any_address_of() {
        let local = expr(HirExprKind::Local(LocalId::new(3)), HirType::I32);
        let b = block(vec![expr_stmt(local)]);
        assert!(collect(&b).is_empty());
    }
}
