//! Pass 1 — collect every local id provably ≥ 0 for the per-fn
//! `index_signedness` analysis.

use super::literal_nonneg;
use axle_hir::visitor::{walk_hir_block, walk_hir_stmt, HirVisit};
use axle_hir::{HirBlock, HirExprKind, HirForPattern, HirStmt, HirStmtKind, LocalId};
use std::collections::HashSet;

/// Collect every local id that is provably ≥ 0 in `body`.
///
/// A local qualifies when it is seeded from a literal-≥0 initialiser (a
/// `let x = <lit≥0>` or a `for x of <lit≥0>..hi` induction) AND is never
/// written afterwards — any `Assign` / `Compound` / `IncDec` / `&x` poisons
/// the proof (this pass does not track value flow). The write set is the
/// shared binding-write set ([`axle_hir::collect_binding_writes`], which
/// records bare-local targets — including one nested in an lvalue index
/// such as `arr[i = -1]` — plus address-of); this pass only adds the seed
/// scan and the demotion.
pub(super) fn compute_nonneg_locals(body: &HirBlock) -> HashSet<LocalId> {
    let written = axle_hir::collect_binding_writes(body).0;
    let mut seeds = NonNegSeeds {
        nonneg: HashSet::new(),
    };
    walk_hir_block(&mut seeds, body);
    seeds.nonneg.retain(|id| !written.contains(id));
    seeds.nonneg
}

/// Seeds the nonneg set from literal-≥0 `let` initialisers and `for-of`
/// range inductions; the shared write-set drives the demotion. A statement
/// kind that carries no such seed simply contributes none — a missed seed
/// is conservative (fewer nonneg locals, never a wrong one).
struct NonNegSeeds {
    nonneg: HashSet<LocalId>,
}

impl HirVisit for NonNegSeeds {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        match &stmt.kind {
            HirStmtKind::VariableDecl(d) => {
                if let Some(init) = &d.init {
                    if literal_nonneg(init) {
                        self.nonneg.insert(d.local);
                    }
                }
            }
            HirStmtKind::ForOf(s) => {
                if let HirForPattern::Identifier(id) = &s.pattern {
                    if let HirExprKind::RangeBinary(r) = &s.iterable.kind {
                        if literal_nonneg(&r.lo) {
                            self.nonneg.insert(*id);
                        }
                    }
                }
            }
            _ => {}
        }
        walk_hir_stmt(self, stmt);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_ast::Mutability;
    use axle_diagnostics::Span;
    use axle_hir::{
        BoundsCheckPolicy, HirAssignExpr, HirExpr, HirIncDecExpr, HirLValue, HirNodeId, HirType,
        HirVariableDecl, IncDecOp, IndexSignedness,
    };

    fn expr(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I64, kind)
    }

    fn int_lit(n: i64) -> HirExpr {
        expr(HirExprKind::IntLiteral(n))
    }

    fn local_read(id: u32) -> HirExpr {
        expr(HirExprKind::Local(LocalId::new(id)))
    }

    fn decl(local: u32, init: Option<HirExpr>) -> HirStmt {
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(local),
                name: format!("v{local}"),
                ty: HirType::I64,
                init,
                mutability: Mutability::Mutable,
            }),
            Span::dummy(),
        )
    }

    fn block(stmts: Vec<HirStmt>) -> HirBlock {
        HirBlock::new(stmts, Span::dummy())
    }

    fn expr_stmt(e: HirExpr) -> HirStmt {
        HirStmt::new(HirStmtKind::Expression(e), Span::dummy())
    }

    fn index_lvalue(receiver: HirExpr, idx: HirExpr) -> HirLValue {
        HirLValue::Index {
            receiver: Box::new(receiver),
            idx: Box::new(idx),
            idx_signedness: IndexSignedness::Signed,
            check: BoundsCheckPolicy::Checked,
        }
    }

    #[test]
    fn test_compute_nonneg_literal_init_seeds_local() {
        // `let i = 0;` with no later write → i is provably nonneg.
        let body = block(vec![decl(0, Some(int_lit(0)))]);
        let set = compute_nonneg_locals(&body);
        assert!(set.contains(&LocalId::new(0)));
    }

    #[test]
    fn test_compute_nonneg_negative_init_does_not_seed_local() {
        // `let i = -1;` → i is not nonneg.
        let body = block(vec![decl(0, Some(int_lit(-1)))]);
        let set = compute_nonneg_locals(&body);
        assert!(!set.contains(&LocalId::new(0)));
    }

    #[test]
    fn test_compute_nonneg_later_assign_demotes_local() {
        // `let i = 0; i = -1;` → any write demotes, even to a literal.
        let assign = expr(HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Local(LocalId::new(0)),
            value: Box::new(int_lit(-1)),
        }));
        let body = block(vec![decl(0, Some(int_lit(0))), expr_stmt(assign)]);
        let set = compute_nonneg_locals(&body);
        assert!(!set.contains(&LocalId::new(0)));
    }

    #[test]
    fn test_compute_nonneg_addrof_demotes_local() {
        // `let i = 0; &i;` → address taken → conservatively demoted.
        let addr = expr(HirExprKind::AddrOf(Box::new(local_read(0))));
        let body = block(vec![decl(0, Some(int_lit(0))), expr_stmt(addr)]);
        let set = compute_nonneg_locals(&body);
        assert!(!set.contains(&LocalId::new(0)));
    }

    #[test]
    fn test_compute_nonneg_forof_literal_lo_seeds_induction() {
        // `for i of 0..n { }` → induction seeded nonneg from `lo = 0`.
        use axle_hir::{HirForOfStmt, HirForPattern, HirRangeBinary, RangeSignedness};
        let range = expr(HirExprKind::RangeBinary(HirRangeBinary {
            inclusive: false,
            lo: Box::new(int_lit(0)),
            hi: Box::new(local_read(9)),
            signedness: RangeSignedness::MixedSigned,
        }));
        let for_of = HirStmt::new(
            HirStmtKind::ForOf(HirForOfStmt {
                pattern: HirForPattern::Identifier(LocalId::new(0)),
                iterable: range,
                body: block(vec![]),
                vectorize_hint: None,
                has_outer_continue: false,
                arena_per_iteration: false,
                unroll_directive: Default::default(),
            }),
            Span::dummy(),
        );
        let set = compute_nonneg_locals(&block(vec![for_of]));
        assert!(set.contains(&LocalId::new(0)));
    }

    #[test]
    fn test_compute_nonneg_assign_in_lvalue_index_demotes() {
        // `let i = 0; arr[i = -1] = 5;` — the write to `i` is nested in
        // the target lvalue's index, not the bare-local target. The shared
        // write-set's canonical descent reaches it, so `i` is demoted and
        // codegen never `zext`s a negative index.
        let nested_assign = expr(HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Local(LocalId::new(0)),
            value: Box::new(int_lit(-1)),
        }));
        let outer = expr(HirExprKind::Assign(HirAssignExpr {
            target: index_lvalue(local_read(1), nested_assign),
            value: Box::new(int_lit(5)),
        }));
        let body = block(vec![decl(0, Some(int_lit(0))), expr_stmt(outer)]);
        let set = compute_nonneg_locals(&body);
        assert!(!set.contains(&LocalId::new(0)));
    }

    #[test]
    fn test_compute_nonneg_incdec_in_lvalue_index_demotes() {
        // `let i = 0; arr[i++] = 5;` — inc-dec nested in the target.
        let bump = expr(HirExprKind::IncDec(HirIncDecExpr {
            target: HirLValue::Local(LocalId::new(0)),
            op: IncDecOp::PostInc,
        }));
        let outer = expr(HirExprKind::Assign(HirAssignExpr {
            target: index_lvalue(local_read(1), bump),
            value: Box::new(int_lit(5)),
        }));
        let body = block(vec![decl(0, Some(int_lit(0))), expr_stmt(outer)]);
        let set = compute_nonneg_locals(&body);
        assert!(!set.contains(&LocalId::new(0)));
    }
}
