//! Pass 1 — collect every local id provably ≥ 0 for the per-fn
//! `index_signedness` analysis.
//!
//! This pass is a **depositor**, not a prover of its own: the seed scan and the
//! demotion below decide what it is willing to claim, it deposits that claim
//! into [`crate::hir_analyses::nonneg_facts`], and the verdict comes back from
//! the one reader every other non-negativity consumer asks. The claim and the
//! reading are then the same thing in two places rather than two arithmetics
//! that agree until they do not.

use std::collections::HashSet;

use axle_hir_core::ids::LocalId;
use axle_interval::{Interval, POS_INF};

use axle_hir::expr::HirExprKind;
use axle_hir::stmt::{HirBlock, HirForPattern, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_block, walk_hir_stmt, HirVisit};

use super::run::literal_nonneg;
use crate::hir_analyses::nonneg_facts::{term_key, NonNegFacts, SRC_INDEX_SIGNEDNESS};

/// Collect every local id that is provably ≥ 0 in `body`.
///
/// A local qualifies when it is seeded from a literal-≥0 initialiser (a
/// `let x = <lit≥0>` or a `for x of <lit≥0>..hi` induction) AND is never
/// written afterwards — any `Assign` / `Compound` / `IncDec` / `&x` poisons
/// the proof (this pass does not track value flow). The write set is the
/// shared binding-write set ([`axle_hir::stmt::HirBlock::binding_writes`], which
/// records bare-local targets — including one nested in an lvalue index
/// such as `arr[i = -1]` — plus address-of); this pass only adds the seed
/// scan and the demotion.
///
/// # The deposit rule, and why the demotion is part of it
///
/// The claim deposited is `[0, +∞)` — a floor with no ceiling — and it is only
/// sound because the demotion is absolute. Axle's integer arithmetic wraps, so a
/// value that starts non-negative and is *written* can be negative one addition
/// later with no trap; this pass reads no value flow, so it cannot tell which
/// write is safe and refuses them all. That argument belongs to the deposit and
/// stays here: the reader is given a floor, not a story about how it survived.
pub(crate) fn compute_nonneg_locals(body: &HirBlock) -> HashSet<LocalId> {
    let mut seeds = NonNegSeeds {
        nonneg: HashSet::new(),
    };
    walk_hir_block(&mut seeds, body);
    if seeds.nonneg.is_empty() {
        return seeds.nonneg;
    }

    let written = body.binding_writes().locals;

    // A seed a write touches is never deposited, so it never reaches the
    // reader — the demotion is the rule, not a filter applied to a verdict.
    seeds
        .nonneg
        .into_iter()
        .filter(|id| !written.contains(id))
        .filter(|&id| claim_holds(id))
        .collect()
}

/// Deposit this pass's claim about `id` and read the verdict back.
///
/// The claim is `[0, +∞)` — the floor the seed scan and the demotion together
/// justify — and the answer is the one reader's, not a comparison written here.
/// A local the key space has no room for deposits nothing, which reads as
/// unproven: the conservative direction, and the only failure this routing has.
fn claim_holds(id: LocalId) -> bool {
    let Some(key) = term_key(u32::from(id)) else {
        return false;
    };
    let mut facts = NonNegFacts::new();
    facts.deposit(key, Interval::range(0, POS_INF), SRC_INDEX_SIGNEDNESS);
    facts.proves_nonneg(key)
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
    use axle_common::Mutability;
    use axle_diagnostics::Span;
    use axle_hir_core::ids::HirNodeId;
    use axle_hir_core::ops::{ArithOp, IncDecOp};
    use axle_hir_core::stamp::Stamped;
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::{AccessBytes, BoundsCheckPolicy, HirLenSource, IndexSignedness};

    use axle_hir::expr::{HirAssignExpr, HirExpr, HirIncDecExpr, HirLValue};
    use axle_hir::stmt::HirVariableDecl;

    use super::*;

    fn expr(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I64, kind)
    }

    fn int_lit(n: i128) -> HirExpr {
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
            check: Stamped::conservative(BoundsCheckPolicy::Checked),
            len_source: HirLenSource::Unknown,
            bytes: AccessBytes::default(),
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
        use axle_hir_core::verdict::RangeSignedness;

        // `for i of 0..n { }` → induction seeded nonneg from `lo = 0`.
        use axle_hir::expr::HirRangeBinary;
        use axle_hir::stmt::{HirForOfStmt, HirForPattern};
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
                bounds_prechecks: Vec::new(),
                has_outer_continue: false,
                meta: Default::default(),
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

    /// The exact frontier of the literal seed: `0` is non-negative and seeds,
    /// `-1` does not (covered above). Pins `>= 0` rather than `> 0` — a rule
    /// tightened to positive would lose the `let i = 0` seed that every
    /// counting loop starts from.
    #[test]
    fn test_compute_nonneg_zero_literal_init_seeds_local() {
        let body = block(vec![decl(0, Some(int_lit(0)))]);
        assert!(compute_nonneg_locals(&body).contains(&LocalId::new(0)));
    }

    /// A `let` with no initialiser has nothing to prove from — it must not
    /// seed. The `d.init` `Option` guard's other direction.
    #[test]
    fn test_compute_nonneg_uninitialised_decl_does_not_seed() {
        let body = block(vec![decl(0, None)]);
        assert!(!compute_nonneg_locals(&body).contains(&LocalId::new(0)));
    }

    /// A non-literal initialiser (`let i = other`) is not a proof, even when
    /// `other` happens to be non-negative — this pass does not track value
    /// flow, and crediting it would stamp `KnownNonNeg` on an index codegen
    /// would then `zext`.
    #[test]
    fn test_compute_nonneg_local_copy_init_does_not_seed() {
        let body = block(vec![decl(0, Some(local_read(9)))]);
        assert!(!compute_nonneg_locals(&body).contains(&LocalId::new(0)));
    }

    /// An arithmetic initialiser is likewise no literal — `0 + 1` is a
    /// constant to a human, an `ArithBinary` to `as_int_literal`.
    #[test]
    fn test_compute_nonneg_arith_init_does_not_seed() {
        use axle_hir_core::ty::ScalarSignedness;

        use axle_hir::expr::HirArithBinary;
        let sum = expr(HirExprKind::ArithBinary(HirArithBinary {
            div: Default::default(),
            op: ArithOp::Add,
            lhs: Box::new(int_lit(0)),
            rhs: Box::new(int_lit(1)),
            unified_ty: HirType::I64,
            signedness: ScalarSignedness::Signed,
            exactness: Default::default(),
        }));
        let body = block(vec![decl(0, Some(sum))]);
        assert!(!compute_nonneg_locals(&body).contains(&LocalId::new(0)));
    }

    /// A write demotes even when it stores a NON-negative value (`i = 5`). The
    /// rule is "seeded and never written", not "never written a negative" — the
    /// pass has no value flow to distinguish them, so the conservative reading
    /// is the only sound one.
    #[test]
    fn test_compute_nonneg_assign_of_nonneg_value_still_demotes() {
        let assign = expr(HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Local(LocalId::new(0)),
            value: Box::new(int_lit(5)),
        }));
        let body = block(vec![decl(0, Some(int_lit(0))), expr_stmt(assign)]);
        assert!(!compute_nonneg_locals(&body).contains(&LocalId::new(0)));
    }

    /// A bare `i++` demotes too — `IncDec` is one of the four write shapes the
    /// shared binding-write set records.
    #[test]
    fn test_compute_nonneg_bare_incdec_demotes_local() {
        let bump = expr(HirExprKind::IncDec(HirIncDecExpr {
            exactness: Default::default(),
            target: HirLValue::Local(LocalId::new(0)),
            op: IncDecOp::PostInc,
        }));
        let body = block(vec![decl(0, Some(int_lit(0))), expr_stmt(bump)]);
        assert!(!compute_nonneg_locals(&body).contains(&LocalId::new(0)));
    }

    /// A write to a DIFFERENT local leaves the seed intact — the demotion is
    /// per-local, not "any write in the body poisons everything".
    #[test]
    fn test_compute_nonneg_write_to_other_local_leaves_seed() {
        let assign = expr(HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Local(LocalId::new(1)),
            value: Box::new(int_lit(-1)),
        }));
        let body = block(vec![
            decl(0, Some(int_lit(0))),
            decl(1, Some(int_lit(0))),
            expr_stmt(assign),
        ]);
        let set = compute_nonneg_locals(&body);
        assert!(set.contains(&LocalId::new(0)));
        assert!(!set.contains(&LocalId::new(1)));
    }

    /// A `for i of -1..n` induction is NOT seeded: the range's `lo` is the
    /// counter's first value, and it is negative.
    #[test]
    fn test_compute_nonneg_forof_negative_lo_does_not_seed_induction() {
        use axle_hir_core::verdict::RangeSignedness;

        use axle_hir::expr::HirRangeBinary;
        use axle_hir::stmt::{HirForOfStmt, HirForPattern};
        let range = expr(HirExprKind::RangeBinary(HirRangeBinary {
            inclusive: false,
            lo: Box::new(int_lit(-1)),
            hi: Box::new(local_read(9)),
            signedness: RangeSignedness::MixedSigned,
        }));
        let for_of = HirStmt::new(
            HirStmtKind::ForOf(HirForOfStmt {
                pattern: HirForPattern::Identifier(LocalId::new(0)),
                iterable: range,
                body: block(vec![]),
                bounds_prechecks: Vec::new(),
                has_outer_continue: false,
                meta: Default::default(),
            }),
            Span::dummy(),
        );
        assert!(!compute_nonneg_locals(&block(vec![for_of])).contains(&LocalId::new(0)));
    }

    /// A `for-of` over a non-literal `lo` (`for i of start..n`) proves nothing
    /// — `start` could be negative. The `literal_nonneg(&r.lo)` guard's other
    /// direction.
    #[test]
    fn test_compute_nonneg_forof_non_literal_lo_does_not_seed_induction() {
        use axle_hir_core::verdict::RangeSignedness;

        use axle_hir::expr::HirRangeBinary;
        use axle_hir::stmt::{HirForOfStmt, HirForPattern};
        let range = expr(HirExprKind::RangeBinary(HirRangeBinary {
            inclusive: false,
            lo: Box::new(local_read(8)),
            hi: Box::new(local_read(9)),
            signedness: RangeSignedness::MixedSigned,
        }));
        let for_of = HirStmt::new(
            HirStmtKind::ForOf(HirForOfStmt {
                pattern: HirForPattern::Identifier(LocalId::new(0)),
                iterable: range,
                body: block(vec![]),
                bounds_prechecks: Vec::new(),
                has_outer_continue: false,
                meta: Default::default(),
            }),
            Span::dummy(),
        );
        assert!(!compute_nonneg_locals(&block(vec![for_of])).contains(&LocalId::new(0)));
    }

    /// A `for-of` over a non-range iterable (an array) carries no `lo` to read,
    /// so the binding is not seeded — the `RangeBinary` shape guard.
    #[test]
    fn test_compute_nonneg_forof_over_array_does_not_seed_binding() {
        use axle_hir::stmt::{HirForOfStmt, HirForPattern};
        let for_of = HirStmt::new(
            HirStmtKind::ForOf(HirForOfStmt {
                pattern: HirForPattern::Identifier(LocalId::new(0)),
                iterable: local_read(9),
                body: block(vec![]),
                bounds_prechecks: Vec::new(),
                has_outer_continue: false,
                meta: Default::default(),
            }),
            Span::dummy(),
        );
        assert!(!compute_nonneg_locals(&block(vec![for_of])).contains(&LocalId::new(0)));
    }

    /// A `for-of` induction the BODY reassigns is demoted: the seed proves the
    /// loop-control value, and a body write replaces it with anything.
    #[test]
    fn test_compute_nonneg_forof_body_writing_induction_demotes_it() {
        use axle_hir_core::verdict::RangeSignedness;

        use axle_hir::expr::HirRangeBinary;
        use axle_hir::stmt::{HirForOfStmt, HirForPattern};
        let assign = expr(HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Local(LocalId::new(0)),
            value: Box::new(int_lit(-1)),
        }));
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
                body: block(vec![expr_stmt(assign)]),
                bounds_prechecks: Vec::new(),
                has_outer_continue: false,
                meta: Default::default(),
            }),
            Span::dummy(),
        );
        assert!(!compute_nonneg_locals(&block(vec![for_of])).contains(&LocalId::new(0)));
    }

    /// A seed inside a nested block is still found — the seed scan is a full
    /// walk, not a top-level-statement scan.
    #[test]
    fn test_compute_nonneg_seed_in_nested_block_is_found() {
        let inner = block(vec![decl(0, Some(int_lit(3)))]);
        let body = block(vec![HirStmt::new(HirStmtKind::Block(inner), Span::dummy())]);
        assert!(compute_nonneg_locals(&body).contains(&LocalId::new(0)));
    }

    #[test]
    fn test_compute_nonneg_incdec_in_lvalue_index_demotes() {
        // `let i = 0; arr[i++] = 5;` — inc-dec nested in the target.
        let bump = expr(HirExprKind::IncDec(HirIncDecExpr {
            exactness: Default::default(),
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

    /// The deposit route in one shot: a seeded, never-written local comes back
    /// proven, and a local whose number leaves no room in the reader's key space
    /// deposits nothing and comes back unproven. The second half is the
    /// conservative direction of the only failure the routing can have.
    #[test]
    fn test_compute_nonneg_unkeyable_local_is_left_unproven() {
        let keyed = block(vec![decl(0, Some(int_lit(0)))]);
        assert!(compute_nonneg_locals(&keyed).contains(&LocalId::new(0)));

        let unkeyable = block(vec![decl(u32::MAX, Some(int_lit(0)))]);
        assert!(!compute_nonneg_locals(&unkeyable).contains(&LocalId::new(u32::MAX)));
    }
}
