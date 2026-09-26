//! Multi-statement loop-body fission for the fill/copy idiom.
//!
//! [`super::recognise::recognise_fill_or_copy`] only matches a loop body that is
//! exactly one `arr[i] = …` statement. A body that also carries other,
//! independent statements alongside it — `for i of 0..n { a[i] = 0;
//! count = count + 1; }` — never reaches that matcher, so no memset /
//! memcpy ever fires for it. [`try_peel`] recognises exactly that shape:
//! it locates the single statement matching the idiom, checks every
//! OTHER statement against [`is_fission_safe_stmt`], and — only when
//! every one of them passes — peels the idiom statement out into its
//! own bulk op, leaving a residual body of the other statements over the
//! same range.
//!
//! ## Independence, kept conservative
//!
//! An "other" statement qualifies only when it is one of:
//!   * `let x = <pure arithmetic leaf>;` (a fresh local, no memory read),
//!   * an uninitialised `let x;`,
//!   * `x = <pure arithmetic leaf>;` / `x += <pure arithmetic leaf>;` /
//!     `x++` / `x--`, all over a **local** target.
//!
//! `HirExpr::is_pure_arith_leaf` already excludes every memory read
//! (`Field` / `Index` / `Deref`), every call, and every allocation, so an
//! "other" statement can neither observe the buffer's contents nor
//! throw. The write target is additionally checked against the
//! induction variable and the buffer-root local(s) the peeled bulk op
//! touches, so an "other" statement can never re-point the array
//! variable (or the loop counter) out from under it.
//!
//! Anything outside this whitelist — an `if`, a nested loop, `break` /
//! `continue` / `return` / `throw`, a call, a field or index store — is
//! rejected. That is not only conservative: it is what makes the split
//! sound. Any of those constructs could make the original loop stop
//! short of `N` iterations on some path, in which case the idiom
//! statement — wherever it sat in the body — would not have run for
//! every index either. A peeled bulk op unconditionally covers the
//! whole range, so it can no longer express "stopped early". Excluding
//! every possible early exit from the whitelist means the residual loop
//! is guaranteed to complete all `N` iterations, exactly like the peeled
//! bulk op — so which one runs first is behaviourally irrelevant.

use std::collections::HashSet;

use axle_hir::{
    HirBlock, HirExpr, HirExprKind, HirLValue, HirRangeBinary, HirStmt, HirStmtKind, LocalId,
};

use super::alias::peel_local;
use super::{recognise, BodyFacts};

/// Peel the single fill/copy idiom statement out of a multi-statement
/// loop body, returning `(bulk_op, residual_body)` when every other
/// statement is [`is_fission_safe_stmt`]. The caller re-wraps
/// `residual_body` in the same loop header it matched `induction` /
/// `range` from.
///
/// `None` when the body isn't fissionable: a tail expression, fewer than
/// two statements, zero or more than one candidate matching the idiom
/// shape (ambiguous — conservatively skipped), or any other statement
/// failing the safety whitelist.
pub(super) fn try_peel(
    induction: LocalId,
    range: &HirRangeBinary,
    body: &HirBlock,
    facts: &BodyFacts<'_>,
) -> Option<(HirStmt, HirBlock)> {
    if body.result.is_some() || body.stmts.len() < 2 {
        return None;
    }
    let mut found: Option<(usize, HirStmt)> = None;
    for (idx, stmt) in body.stmts.iter().enumerate() {
        let HirStmtKind::Expression(e) = &stmt.kind else {
            continue;
        };
        let HirExprKind::Assign(assign) = &e.kind else {
            continue;
        };
        let Some(bulk) = recognise::recognise_assign(induction, range, assign, stmt.span, facts)
        else {
            continue;
        };
        if found.is_some() {
            // More than one statement matches the idiom shape: ambiguous,
            // leave the loop untouched rather than guess which to peel.
            return None;
        }
        found = Some((idx, bulk));
    }
    let (peeled_idx, bulk) = found?;
    let touched = touched_locals(induction, &bulk)?;
    let all_others_safe = body
        .stmts
        .iter()
        .enumerate()
        .filter(|(idx, _)| *idx != peeled_idx)
        .all(|(_, stmt)| is_fission_safe_stmt(stmt, &touched));
    if !all_others_safe {
        return None;
    }
    let residual_stmts: Vec<HirStmt> = body
        .stmts
        .iter()
        .enumerate()
        .filter(|(idx, _)| *idx != peeled_idx)
        .map(|(_, s)| s.clone())
        .collect();
    Some((bulk, HirBlock::new(residual_stmts, body.span)))
}

/// The induction variable plus the buffer-root local(s) the peeled bulk
/// op touches — an "other" statement must write none of these. `None`
/// when the bulk is not one of the three array-bulk statements
/// `recognise_assign` produces: fission then declines (fail-safe), rather
/// than under-populate `touched` and let a buffer-reassigning statement
/// slip through as "independent".
fn touched_locals(induction: LocalId, bulk: &HirStmt) -> Option<HashSet<LocalId>> {
    let mut touched = HashSet::new();
    touched.insert(induction);
    let roots: [Option<LocalId>; 2] = match &bulk.kind {
        HirStmtKind::ArrayFill(f) => [peel_local(&f.dst), None],
        HirStmtKind::ArrayCopy(c) => [peel_local(&c.dst), peel_local(&c.src)],
        // `dst` and `src` share one buffer root by construction
        // (`array_move.rs` requires it), so the single `dst` root covers both.
        HirStmtKind::ArrayMove(m) => [peel_local(&m.dst), None],
        _ => return None,
    };
    touched.extend(roots.into_iter().flatten());
    Some(touched)
}

/// `true` when `stmt` cannot possibly read or write the peeled bulk op's
/// buffer(s), and cannot end the loop early — see the module docs for
/// why both properties fall out of the same narrow whitelist.
fn is_fission_safe_stmt(stmt: &HirStmt, touched: &HashSet<LocalId>) -> bool {
    match &stmt.kind {
        HirStmtKind::VariableDecl(vd) => {
            !touched.contains(&vd.local) && vd.init.as_ref().is_none_or(|i| i.is_pure_arith_leaf())
        }
        HirStmtKind::Expression(e) => is_fission_safe_expr(e, touched),
        _ => false,
    }
}

/// `true` for `x = <pure arith leaf>` / `x += <pure arith leaf>` / `x++`
/// / `x--` over a **local** target not in `touched`.
fn is_fission_safe_expr(expr: &HirExpr, touched: &HashSet<LocalId>) -> bool {
    let Some(target) = expr.lvalue_write_target() else {
        return false;
    };
    let HirLValue::Local(local) = target else {
        return false;
    };
    if touched.contains(local) {
        return false;
    }
    match &expr.kind {
        HirExprKind::Assign(a) => a.value.is_pure_arith_leaf(),
        HirExprKind::Compound(c) => c.value.is_pure_arith_leaf(),
        HirExprKind::IncDec(_) => true,
        // Every other expression kind either isn't a write at all (and
        // `lvalue_write_target` above would have returned `None`) or
        // writes through a place / calls / allocates — outside the
        // whitelist.
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use axle_common::Mutability;
    use axle_diagnostics::Span;
    use axle_hir::{
        AccessBytes, ArithOp, BoundsCheckPolicy, HirAllocStrategy, HirArithBinary, HirAssignExpr,
        HirIndexExpr, HirLenSource, HirNodeId, HirType, HirVariableDecl, IndexSignedness,
        ScalarSignedness,
    };

    use std::collections::HashMap;

    use super::super::alias::AliasMap;
    use super::*;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    /// A `LocalId → element-count` proof map covering every buffer local
    /// these tests use (0 and 4), sized generously (16) so both the
    /// `0..8` fills and the `a[i] = a[i + 1]` shift — whose source reaches
    /// index 8 — are provably in range. Mirrors what
    /// `axle_hir_facts::place::counts::trusted_buf_counts` builds.
    fn counts() -> HashMap<LocalId, u64> {
        [(0u32, 16u64), (4, 16)]
            .into_iter()
            .map(|(id, n)| (LocalId::new(id), n))
            .collect()
    }

    fn int_lit(v: i128) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::IntLiteral(v),
        )
    }

    fn local(id: u32, ty: HirType) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            ty,
            HirExprKind::Local(LocalId::new(id)),
        )
    }

    fn fill_stmt(dst_id: u32, idx_id: u32, value: HirExpr) -> HirStmt {
        HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(
                HirNodeId::new(0),
                sp(),
                HirType::Unit,
                HirExprKind::Assign(HirAssignExpr {
                    target: HirLValue::Index {
                        receiver: Box::new(local(
                            dst_id,
                            HirType::HeapOwned(Box::new(HirType::I32)),
                        )),
                        idx: Box::new(local(idx_id, HirType::I64)),
                        idx_signedness: IndexSignedness::default(),
                        check: BoundsCheckPolicy::default(),
                        len_source: HirLenSource::Unknown,
                        bytes: AccessBytes::default(),
                    },
                    value: Box::new(value),
                }),
            )),
            sp(),
        )
    }

    fn counter_incr(id: u32) -> HirStmt {
        HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(
                HirNodeId::new(0),
                sp(),
                HirType::I32,
                HirExprKind::Assign(HirAssignExpr {
                    target: HirLValue::Local(LocalId::new(id)),
                    value: Box::new(HirExpr::new(
                        HirNodeId::new(0),
                        sp(),
                        HirType::I32,
                        HirExprKind::ArithBinary(HirArithBinary {
                            div: Default::default(),
                            signedness: ScalarSignedness::default(),
                            op: ArithOp::Add,
                            lhs: Box::new(local(id, HirType::I32)),
                            rhs: Box::new(int_lit(1)),
                            unified_ty: HirType::I32,
                            exactness: Default::default(),
                        }),
                    )),
                }),
            )),
            sp(),
        )
    }

    fn range8() -> HirRangeBinary {
        HirRangeBinary {
            inclusive: false,
            lo: Box::new(int_lit(0)),
            hi: Box::new(int_lit(8)),
            signedness: Default::default(),
        }
    }

    /// A fill statement alongside an independent counter update peels
    /// into the `ArrayFill` plus a one-statement residual body.
    #[test]
    fn test_try_peel_independent_counter_peels_the_fill() {
        let body = HirBlock::new(vec![fill_stmt(0, 1, int_lit(0)), counter_incr(2)], sp());
        let aliases = AliasMap::build(&HirBlock::new(vec![], sp()));
        let (bulk, residual) = try_peel(
            LocalId::new(1),
            &range8(),
            &body,
            &BodyFacts::of(&aliases, &counts(), &HashSet::new()),
        )
        .expect("must peel");
        assert!(matches!(bulk.kind, HirStmtKind::ArrayFill(_)));
        assert_eq!(residual.stmts.len(), 1);
        assert!(matches!(residual.stmts[0].kind, HirStmtKind::Expression(_)));
    }

    /// A single-statement body has nothing to fission — `try_peel`
    /// leaves it to the direct [`super::recognise::recognise_fill_or_copy`] match.
    #[test]
    fn test_try_peel_single_statement_body_returns_none() {
        let body = HirBlock::new(vec![fill_stmt(0, 1, int_lit(0))], sp());
        let aliases = AliasMap::build(&HirBlock::new(vec![], sp()));
        assert!(try_peel(
            LocalId::new(1),
            &range8(),
            &body,
            &BodyFacts::of(&aliases, &counts(), &HashSet::new())
        )
        .is_none());
    }

    /// No statement in the body matches the idiom shape at all.
    #[test]
    fn test_try_peel_no_idiom_candidate_returns_none() {
        let body = HirBlock::new(vec![counter_incr(2), counter_incr(3)], sp());
        let aliases = AliasMap::build(&HirBlock::new(vec![], sp()));
        assert!(try_peel(
            LocalId::new(1),
            &range8(),
            &body,
            &BodyFacts::of(&aliases, &counts(), &HashSet::new())
        )
        .is_none());
    }

    /// Two statements both matching the idiom shape is ambiguous.
    #[test]
    fn test_try_peel_two_idiom_candidates_is_ambiguous() {
        let body = HirBlock::new(
            vec![fill_stmt(0, 1, int_lit(0)), fill_stmt(4, 1, int_lit(0))],
            sp(),
        );
        let aliases = AliasMap::build(&HirBlock::new(vec![], sp()));
        assert!(try_peel(
            LocalId::new(1),
            &range8(),
            &body,
            &BodyFacts::of(&aliases, &counts(), &HashSet::new())
        )
        .is_none());
    }

    /// An other-statement that reads the buffer via an index load is
    /// outside the pure-arith-leaf whitelist and blocks the peel.
    #[test]
    fn test_try_peel_other_stmt_reads_buffer_is_rejected() {
        let read_buffer = HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(
                HirNodeId::new(0),
                sp(),
                HirType::Unit,
                HirExprKind::Assign(HirAssignExpr {
                    target: HirLValue::Local(LocalId::new(2)),
                    value: Box::new(HirExpr::new(
                        HirNodeId::new(0),
                        sp(),
                        HirType::I32,
                        HirExprKind::Index(HirIndexExpr {
                            receiver: Box::new(local(
                                0,
                                HirType::HeapOwned(Box::new(HirType::I32)),
                            )),
                            idx: Box::new(local(1, HirType::I64)),
                            idx_signedness: IndexSignedness::default(),
                            check: BoundsCheckPolicy::default(),
                            len_source: HirLenSource::Unknown,
                            bytes: AccessBytes::default(),
                        }),
                    )),
                }),
            )),
            sp(),
        );
        let body = HirBlock::new(vec![fill_stmt(0, 1, int_lit(0)), read_buffer], sp());
        let aliases = AliasMap::build(&HirBlock::new(vec![], sp()));
        assert!(try_peel(
            LocalId::new(1),
            &range8(),
            &body,
            &BodyFacts::of(&aliases, &counts(), &HashSet::new())
        )
        .is_none());
    }

    /// An other-statement that reassigns the buffer local itself must
    /// block the peel — the residual loop could re-point the buffer the
    /// bulk op already assumed distinct.
    #[test]
    fn test_try_peel_other_stmt_reassigns_buffer_is_rejected() {
        let reassign_buffer = HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(
                HirNodeId::new(0),
                sp(),
                HirType::Unit,
                HirExprKind::Assign(HirAssignExpr {
                    target: HirLValue::Local(LocalId::new(0)),
                    value: Box::new(local(5, HirType::HeapOwned(Box::new(HirType::I32)))),
                }),
            )),
            sp(),
        );
        let body = HirBlock::new(vec![fill_stmt(0, 1, int_lit(0)), reassign_buffer], sp());
        let aliases = AliasMap::build(&HirBlock::new(vec![], sp()));
        assert!(try_peel(
            LocalId::new(1),
            &range8(),
            &body,
            &BodyFacts::of(&aliases, &counts(), &HashSet::new())
        )
        .is_none());
    }

    /// `a[i] = a[i + 1]` is recognised as an `ArrayMove` (shift-left, the
    /// sound direction). When the residual statement reassigns the shifted
    /// buffer (`a = c`), fission must decline just as it does for a fill —
    /// the peeled `memmove` runs over the whole range while the residual
    /// loop re-points `a`, so peeling would be a miscompile. Guards that the
    /// `ArrayMove` bulk's buffer root reaches `touched_locals` (an earlier
    /// wildcard silently dropped it).
    #[test]
    fn test_try_peel_array_move_bulk_reassigning_buffer_is_rejected() {
        // `a[i] = a[i + 1]` over `a = local 0`, induction `i = local 1`.
        let idx_plus_one = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I64,
            HirExprKind::ArithBinary(HirArithBinary {
                div: Default::default(),
                signedness: ScalarSignedness::default(),
                op: ArithOp::Add,
                lhs: Box::new(local(1, HirType::I64)),
                rhs: Box::new(int_lit(1)),
                unified_ty: HirType::I64,
                exactness: Default::default(),
            }),
        );
        let src_load = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::Index(HirIndexExpr {
                receiver: Box::new(local(0, HirType::HeapOwned(Box::new(HirType::I32)))),
                idx: Box::new(idx_plus_one),
                idx_signedness: IndexSignedness::default(),
                check: BoundsCheckPolicy::default(),
                len_source: HirLenSource::Unknown,
                bytes: AccessBytes::default(),
            }),
        );
        let shift = fill_stmt(0, 1, src_load);
        let reassign_buffer = HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(
                HirNodeId::new(0),
                sp(),
                HirType::Unit,
                HirExprKind::Assign(HirAssignExpr {
                    target: HirLValue::Local(LocalId::new(0)),
                    value: Box::new(local(5, HirType::HeapOwned(Box::new(HirType::I32)))),
                }),
            )),
            sp(),
        );
        let body = HirBlock::new(vec![shift, reassign_buffer], sp());
        let aliases = AliasMap::build(&HirBlock::new(vec![], sp()));
        assert!(
            try_peel(
                LocalId::new(1),
                &range8(),
                &body,
                &BodyFacts::of(&aliases, &counts(), &HashSet::new())
            )
            .is_none(),
            "an ArrayMove peel whose buffer the residual reassigns must be declined"
        );
    }

    /// An `if` in the body — a possible early-exit shape — is outside
    /// the whitelist and blocks the peel even though it never touches
    /// the buffer.
    #[test]
    fn test_try_peel_other_stmt_if_is_rejected() {
        let if_stmt = HirStmt::new(
            HirStmtKind::If(axle_hir::HirIfStmt {
                condition: HirExpr::new(
                    HirNodeId::new(0),
                    sp(),
                    HirType::Bool,
                    HirExprKind::BoolLiteral(true),
                ),
                then_block: HirBlock::new(vec![], sp()),
                else_arm: None,
            }),
            sp(),
        );
        let body = HirBlock::new(vec![fill_stmt(0, 1, int_lit(0)), if_stmt], sp());
        let aliases = AliasMap::build(&HirBlock::new(vec![], sp()));
        assert!(try_peel(
            LocalId::new(1),
            &range8(),
            &body,
            &BodyFacts::of(&aliases, &counts(), &HashSet::new())
        )
        .is_none());
    }

    /// A `let` whose init is a fresh allocation (not a pure arith leaf)
    /// is outside the whitelist and blocks the peel.
    #[test]
    fn test_try_peel_other_stmt_alloc_decl_is_rejected() {
        let alloc_decl = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(9),
                name: "b".into(),
                ty: HirType::HeapOwned(Box::new(HirType::I32)),
                init: Some(HirExpr::new(
                    HirNodeId::new(0),
                    sp(),
                    HirType::HeapOwned(Box::new(HirType::I32)),
                    HirExprKind::ArrayRepeat {
                        value: Box::new(int_lit(0)),
                        count: Box::new(int_lit(4)),
                        uninit_ok: false,
                        strategy: HirAllocStrategy::default(),
                        fill_byte: None,
                        headered: false,
                    },
                )),
                mutability: Mutability::Mutable,
            }),
            sp(),
        );
        let body = HirBlock::new(vec![fill_stmt(0, 1, int_lit(0)), alloc_decl], sp());
        let aliases = AliasMap::build(&HirBlock::new(vec![], sp()));
        assert!(try_peel(
            LocalId::new(1),
            &range8(),
            &body,
            &BodyFacts::of(&aliases, &counts(), &HashSet::new())
        )
        .is_none());
    }
}
