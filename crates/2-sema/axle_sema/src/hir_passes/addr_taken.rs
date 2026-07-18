//! Whole-function "address-taken binding" set — the conservative aliasing
//! floor the value optimisers (LICM, CSE) lean on.
//!
//! Pipeline role: a pure classifier over a function body, read by the value
//! movers to close an enclosing-scope aliasing hole.
//! `axle_hir::record_binding_write` already treats an `&x` *inside* the
//! scanned window as a write to `x`; but a value optimiser scans only a loop
//! body ([`super::licm`]) or a single block ([`super::cse`]). An `&x` taken in
//! an **enclosing** scope, paired with a `*p = …` store *inside* the scanned
//! window, is invisible to it — the deref store leaves the binding's own value
//! and is ignored, and the address-of sits out of frame — so the binding
//! wrongly reads as loop-invariant / block-stable and a stale value is hoisted
//! or CSE'd (a silent miscompile). This collector closes that hole: it gathers
//! every binding whose address is taken *anywhere* in the function, so a caller
//! that observes the scanned window writing memory can mark them all volatile.
//!
//! Entry invariant: the HIR is built. Exit invariant: none (pure read, no
//! mutation, no diagnostics).

use std::collections::HashSet;

use axle_hir::visitor::{walk_hir_expr, HirVisit};
use axle_hir::{HirBlock, HirExpr, HirExprKind, LocalId, ParamId};

/// The bindings whose address is taken somewhere in a function. A store
/// through the resulting pointer can change one without a syntactic
/// reassignment, so a value optimiser must treat these as volatile whenever
/// the window it scans writes memory.
#[derive(Default)]
pub(crate) struct AddressTaken {
    pub(crate) locals: HashSet<LocalId>,
    pub(crate) params: HashSet<ParamId>,
}

impl AddressTaken {
    /// `true` when nothing in the function is address-taken — the common
    /// case, letting a caller skip the poisoning entirely.
    pub(crate) fn is_empty(&self) -> bool {
        self.locals.is_empty() && self.params.is_empty()
    }
}

/// Collect every binding whose address is taken (`&x` over a bare
/// `Local` / `Param` leaf) anywhere in `body`. Mirrors
/// `record_binding_write`'s own `AddrOf(Local)` criterion, widened to the
/// whole function and to `Param`: those are exactly the leaves a later store
/// through the pointer can mutate in place.
pub(crate) fn collect(body: &HirBlock) -> AddressTaken {
    let mut c = Collector {
        taken: AddressTaken::default(),
    };
    c.visit_block(body);
    c.taken
}

struct Collector {
    taken: AddressTaken,
}

impl HirVisit for Collector {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::AddrOf(inner) = &expr.kind {
            match &inner.kind {
                HirExprKind::Local(l) => {
                    self.taken.locals.insert(*l);
                }
                HirExprKind::Param(p) => {
                    self.taken.params.insert(*p);
                }
                // `&x.field` / `&arr[i]` hand out a pointer into the pointee,
                // not to the bare binding's own value; a store through them
                // never reassigns the by-value scalar the optimisers protect.
                _ => {}
            }
        }
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::{HirNodeId, HirStmt, HirStmtKind, HirType};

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
    fn test_collect_is_empty_without_any_address_of() {
        let local = expr(HirExprKind::Local(LocalId::new(3)), HirType::I32);
        let b = block(vec![expr_stmt(local)]);
        assert!(collect(&b).is_empty());
    }
}
