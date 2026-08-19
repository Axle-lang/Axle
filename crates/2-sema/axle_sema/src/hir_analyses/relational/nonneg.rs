//! Non-negativity of locals — the lower-bound witness the relational upper
//! bound needs, for *computed* indices the shared `compute_nonneg_locals`
//! (literal seeds, demoted on any write) misses.
//!
//! A local is non-negative when every value it can hold is `≥ 0`. This pass
//! proves it by a least fixpoint over the definitions: a local is non-negative
//! when it has a non-negative initialiser and **every** write keeps it so,
//! where "non-negative" is evaluated over the already-proven set **plus the
//! local itself** (the induction hypothesis: `let i = 0; i = i + 1` — `i`'s
//! write `i + 1` is non-negative *given* `i` is). The arithmetic rules admit
//! only the **overflow-safe** sign facts of two's-complement i64 ops — a
//! `nonneg` local's `≥ 0` is trusted at runtime with no upper co-bound, so a
//! rule that can wrap negative is unsound: `a / b`, `a % b` (`∈ [0, a]` / `[0,
//! b)` for non-negative operands, no overflow), `a & b` (`≥ 0` when *either*
//! operand is — its sign bit is 0), a non-negative literal, `arr.length`, and
//! the **self-induction step** `slf + c` (`c` a non-negative literal — a loop
//! counter, wrapping only after ~2^63 increments). A general `a + b` and any
//! `a * b` are **rejected**: they wrap to a negative in one step with large
//! inputs (a reproduced OOB). Everything else — a call, a parameter (unknown
//! sign), a subtraction, a cast (may truncate) — is not non-negative and the
//! local is excluded (the conservative direction: an unproven index keeps its
//! bounds check).

use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{
    ArithOp, BitOp, HirBlock, HirExpr, HirExprKind, HirLValue, HirStmt, HirStmtKind, LocalId,
};
use std::collections::{HashMap, HashSet};

/// The locals proven `≥ 0` (see the module doc). Sound to union with
/// `compute_nonneg_locals` for a lower-bound check.
pub(super) fn nonneg_locals(body: &HirBlock) -> HashSet<LocalId> {
    let mut defs = DefScan {
        defs: HashMap::new(),
        excluded: HashSet::new(),
    };
    for stmt in &body.stmts {
        defs.visit_stmt(stmt);
    }
    // The block's tail expression is a definition site too: a demoting write
    // parked in `body.result` (`{ …; i = i - 100; arr[i] }`) must reach the
    // exclusion / def scan, or a wrongly-proven `i ≥ 0` elides the lower-bound
    // check over a negative index — a silent OOB.
    if let Some(r) = &body.result {
        defs.visit_expr(r);
    }

    // Least fixpoint: repeatedly admit a local whose every definition is
    // non-negative under the current set plus itself, until nothing new is
    // admitted. Monotone and bounded by the local count, so it terminates.
    let mut nonneg: HashSet<LocalId> = HashSet::new();
    loop {
        let mut changed = false;
        for (&l, exprs) in &defs.defs {
            if nonneg.contains(&l) || defs.excluded.contains(&l) || exprs.is_empty() {
                continue;
            }
            if exprs.iter().all(|e| is_nonneg(e, &nonneg, l)) {
                nonneg.insert(l);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    nonneg
}

/// Per-local defining expressions and the exclusion set (a write that cannot
/// preserve non-negativity — an address-of, a decrement, a non-`+=` compound).
struct DefScan {
    defs: HashMap<LocalId, Vec<HirExpr>>,
    excluded: HashSet<LocalId>,
}

impl HirVisit for DefScan {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(d) = &stmt.kind {
            match d.init.as_ref() {
                Some(init) => self.defs.entry(d.local).or_default().push(init.clone()),
                // An uninitialised local has an unknown first value.
                None => {
                    self.excluded.insert(d.local);
                }
            }
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            HirExprKind::Assign(a) => {
                if let HirLValue::Local(l) = &a.target {
                    self.defs.entry(*l).or_default().push((*a.value).clone());
                }
            }
            HirExprKind::Compound(c) => {
                if let HirLValue::Local(l) = &c.target {
                    // `l += k` (k a non-negative literal) preserves `l ≥ 0`;
                    // every other compound may cross zero.
                    let preserving = matches!(c.op, axle_hir::CompoundOp::Arith(ArithOp::Add))
                        && matches!(&c.value.kind, HirExprKind::IntLiteral(k) if *k >= 0);
                    if !preserving {
                        self.excluded.insert(*l);
                    }
                }
            }
            HirExprKind::IncDec(d) => {
                if let HirLValue::Local(l) = &d.target {
                    let is_inc = matches!(
                        d.op,
                        axle_hir::IncDecOp::PreInc | axle_hir::IncDecOp::PostInc
                    );
                    if !is_inc {
                        self.excluded.insert(*l);
                    }
                }
            }
            HirExprKind::AddrOf(inner) => {
                if let HirExprKind::Local(l) = &inner.kind {
                    self.excluded.insert(*l);
                }
            }
            _ => {}
        }
        walk_hir_expr(self, expr);
    }
}

/// `true` when `base op step` is the self-induction step `slf + c` (`base ==
/// slf`, `step` a non-negative literal) — a loop counter / accumulator
/// increment. This is the only additive form trusted `≥ 0`: it wraps only after
/// ~2^63 increments, whereas `a + b` of two arbitrary non-negatives wraps in one
/// step with large inputs.
fn is_induction_step(base: &HirExpr, step: &HirExpr, slf: LocalId) -> bool {
    matches!(&base.kind, HirExprKind::Local(id) if *id == slf)
        && matches!(&step.kind, HirExprKind::IntLiteral(k) if *k >= 0)
}

/// `true` when `e` is provably `≥ 0` given the proven-non-negative `set` and the
/// self-hypothesis `slf` (the local being classified, assumed non-negative for
/// its own inductive definition).
fn is_nonneg(e: &HirExpr, set: &HashSet<LocalId>, slf: LocalId) -> bool {
    match &e.kind {
        HirExprKind::IntLiteral(k) => *k >= 0,
        HirExprKind::ArrayLen(_) => true,
        HirExprKind::Local(id) => *id == slf || set.contains(id),
        HirExprKind::ArithBinary(b) => match b.op {
            // `a / b` and `a % b` stay `≥ 0` for non-negative operands *and*
            // cannot overflow: `a / b ∈ [0, a]` (the `INT_MIN / -1` overflow
            // needs a negative dividend, excluded here; `b = 0` traps first) and
            // `a % b ∈ [0, b)`. So this static `≥ 0` proof — which the runtime
            // never re-checks — is honoured at runtime.
            ArithOp::Div | ArithOp::Mod => {
                is_nonneg(&b.lhs, set, slf) && is_nonneg(&b.rhs, set, slf)
            }
            // Only the **self-induction step** `slf + c` / `c + slf` (`c` a
            // non-negative literal) is kept for `+`: a loop counter / accumulator
            // wraps only after ~2^63 increments (unreachable in bounded
            // execution). A general `a + b` of two non-negatives — and any
            // `a * b` — wraps to a **negative** in ONE step with large inputs
            // (i64 two's-complement, no trap). Admitting those would let a
            // wrapped-negative index pass the runtime `< len` guard while its
            // statically-elided `≥ 0` lower bound (the one this proof drops) is
            // exactly what the wrap violates — a real OOB, reproduced. Unlike an
            // *access* elision, which also proves `idx < len < 2^48` at the same
            // site, a `nonneg` local's `≥ 0` is trusted with no upper co-bound.
            ArithOp::Add => {
                is_induction_step(&b.lhs, &b.rhs, slf) || is_induction_step(&b.rhs, &b.lhs, slf)
            }
            ArithOp::Mul | ArithOp::Sub => false,
        },
        // a & b ≥ 0 when either operand is (its sign bit is 0).
        HirExprKind::BitBinary(b) if matches!(b.op, BitOp::And) => {
            is_nonneg(&b.lhs, set, slf) || is_nonneg(&b.rhs, set, slf)
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::{HirArithBinary, HirNodeId, HirType, ScalarSignedness};

    fn node(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I64, kind)
    }

    fn local(id: u32) -> HirExpr {
        node(HirExprKind::Local(LocalId::new(id)))
    }

    fn lit(k: i128) -> HirExpr {
        node(HirExprKind::IntLiteral(k))
    }

    fn arith(op: ArithOp, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        node(HirExprKind::ArithBinary(HirArithBinary {
            div: Default::default(),
            op,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
            unified_ty: HirType::I64,
            signedness: ScalarSignedness::Signed,
        }))
    }

    fn empty() -> HashSet<LocalId> {
        HashSet::new()
    }

    #[test]
    fn test_nonneg_modulo_needs_both_operands_nonneg() {
        // `i % len` ≥ 0 when the dividend `i` (self) AND the divisor are — sound
        // under either `%` convention.
        let by_len = arith(
            ArithOp::Mod,
            local(0),
            node(HirExprKind::ArrayLen(axle_hir::HirArrayLen {
                receiver: Box::new(local(3)),
                len_source: axle_hir::HirLenSource::Header,
            })),
        );
        assert!(
            is_nonneg(&by_len, &empty(), LocalId::new(0)),
            "self % a.length"
        );
        // `i % k` with an unknown-sign divisor `k` is NOT proven (a floored `%`
        // by a negative `k` could be negative).
        let by_unknown = arith(ArithOp::Mod, local(0), local(9));
        assert!(
            !is_nonneg(&by_unknown, &empty(), LocalId::new(0)),
            "self % unknown divisor is not provable non-negative"
        );
    }

    #[test]
    fn test_nonneg_div_and_mul_need_both_operands() {
        let both = arith(ArithOp::Div, lit(10), local(0));
        assert!(is_nonneg(&both, &empty(), LocalId::new(0)), "10 / self");
        let neg_lit = arith(ArithOp::Mul, lit(-1), local(0));
        assert!(!is_nonneg(&neg_lit, &empty(), LocalId::new(0)), "-1 * self");
    }

    #[test]
    fn test_nonneg_subtraction_is_never_proven() {
        let e = arith(ArithOp::Sub, local(0), lit(1));
        assert!(
            !is_nonneg(&e, &empty(), LocalId::new(0)),
            "self - 1 may be -1"
        );
    }
    #[test]
    fn test_is_nonneg_rejects_overflow_prone_add_mul_keeps_induction() {
        use std::collections::HashSet;
        let mut set: HashSet<LocalId> = HashSet::new();
        set.insert(LocalId::new(1)); // local#1 assumed non-negative
        set.insert(LocalId::new(2));
        let slf = LocalId::new(9);
        // `a * b` of two non-negatives: NOT proven ≥0 (i64 overflow wraps negative).
        assert!(!is_nonneg(
            &arith(ArithOp::Mul, local(1), local(2)),
            &set,
            slf
        ));
        // `a + b` of two non-negatives: NOT proven (same wrap risk).
        assert!(!is_nonneg(
            &arith(ArithOp::Add, local(1), local(2)),
            &set,
            slf
        ));
        // A general `a + literal` where `a` is not the induction local: NOT kept.
        assert!(!is_nonneg(
            &arith(ArithOp::Add, local(1), lit(5)),
            &set,
            slf
        ));
        // The self-induction step `slf + c` (loop counter / accumulator): kept.
        assert!(is_nonneg(&arith(ArithOp::Add, local(9), lit(1)), &set, slf));
        assert!(is_nonneg(&arith(ArithOp::Add, lit(1), local(9)), &set, slf));
        // `a / b`, `a % b`, `a & b` of non-negatives: overflow-safe, kept.
        assert!(is_nonneg(
            &arith(ArithOp::Div, local(1), local(2)),
            &set,
            slf
        ));
        assert!(is_nonneg(
            &arith(ArithOp::Mod, local(1), local(2)),
            &set,
            slf
        ));
    }

    /// A local seeded non-negative (`let i = 5`) but demoted (`i = i - 100`) in a
    /// write parked in the block **tail expression** (`body.result`) must not be
    /// proven `≥ 0`. Reddens without the `body.result` scan: the tail write is
    /// missed, `i`'s only seen def is the `5`, and `i` is wrongly admitted — a
    /// false `≥ 0` that elides the lower-bound check over `i - 100 = -95`.
    #[test]
    fn test_nonneg_locals_excludes_a_local_demoted_in_the_block_tail() {
        use axle_diagnostics::Span;
        use axle_hir::{
            HirAssignExpr, HirBlock, HirNodeId, HirStmt, HirStmtKind, HirType, HirVariableDecl,
        };

        let decl = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(0),
                name: "i".into(),
                ty: HirType::I64,
                init: Some(lit(5)),
                mutability: axle_ast::Mutability::Const,
            }),
            Span::dummy(),
        );
        let mut body = HirBlock::new(vec![decl], Span::dummy());
        // The demoting write lives ONLY in the tail expression.
        body.result = Some(Box::new(HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I64,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(LocalId::new(0)),
                value: Box::new(arith(ArithOp::Sub, local(0), lit(100))),
            }),
        )));
        assert!(
            !nonneg_locals(&body).contains(&LocalId::new(0)),
            "a local demoted `i = i - 100` in the block tail must not be proven ≥ 0"
        );
    }
}
