//! Multi-statement loop-body fission for the fill/copy idiom.
//!
//! [`super::recognise::recognise_fill_or_copy`] matches only a body that is exactly
//! one `arr[i] = …`; a body carrying independent statements alongside it
//! (`a[i] = 0; count = count + 1;`) never reaches it. [`try_peel`] locates the idiom
//! statement, checks every *other* statement against [`is_fission_safe_stmt`], and —
//! only when all pass — peels the idiom out into its own bulk op over the same
//! range, leaving the others as the residual body.
//!
//! The whitelist — a fresh local from a pure arithmetic leaf, an uninitialised
//! `let`, a local-target assignment over one — is conservative on purpose, and
//! it is soundness rather than caution: any excluded construct (`if`, a nested
//! loop, `break` / `continue` / `return` / `throw`, a call, a field or index
//! store) could stop the original loop short of `N` on some path, and a peeled
//! bulk op unconditionally covers the whole range, so it cannot express
//! "stopped early". Excluding every early exit guarantees the residual loop
//! completes all `N` iterations, so which one runs first is behaviourally
//! irrelevant.
//!
//! Write targets are additionally checked against every local the peeled op or
//! the loop header reads — the induction variable, the buffer roots, the range
//! bound and the fill value — so no "other" statement can re-point the array,
//! the counter, or a bound/operand the bulk op evaluates only once.
//!
//! The peel leaves the residual loop over the same range, so both the bulk op and
//! the loop cover `0..n`; fission decides only which runs first, never what either
//! covers — which is why the whitelist is a soundness condition, not a heuristic.

use std::collections::HashSet;

use axle_hir_core::ids::LocalId;

use axle_hir::expr::{HirExpr, HirExprKind, HirLValue, HirRangeBinary};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

use super::recognise::NormalisedLoop;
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
    lp: NormalisedLoop<'_>,
    body: &HirBlock,
    facts: &BodyFacts<'_>,
) -> Option<(HirStmt, HirBlock)> {
    let induction = lp.induction;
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
        let Some(bulk) = recognise::recognise_assign(lp.with_span(stmt.span), assign, facts) else {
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
    let touched = touched_locals(induction, lp.range, &bulk)?;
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

/// Every local whose write by a sibling would make the residual loop and the
/// peeled op disagree: the induction, the buffer root(s), and the locals read
/// by the loop's range, the bulk op's own range, or the fill value.
///
/// `None` when `bulk` is not one of the three array-bulk statements
/// [`recognise::recognise_assign`] produces — fission then declines rather than
/// under-populate `touched`.
fn touched_locals(
    induction: LocalId,
    range: &HirRangeBinary,
    bulk: &HirStmt,
) -> Option<HashSet<LocalId>> {
    let mut touched = HashSet::new();
    touched.insert(induction);
    extend_range_reads(&mut touched, range);
    let roots: [Option<LocalId>; 2] = match &bulk.kind {
        HirStmtKind::ArrayFill(f) => {
            extend_range_reads(&mut touched, &f.range);
            touched.extend(f.value.local_reads());
            [f.dst.reads_local_under_casts(), None]
        }
        HirStmtKind::ArrayCopy(c) => {
            extend_range_reads(&mut touched, &c.range);
            [
                c.dst.reads_local_under_casts(),
                c.src.reads_local_under_casts(),
            ]
        }
        // `dst` and `src` share one buffer root by construction
        // (`array_move.rs` requires it), so the single `dst` root covers both.
        HirStmtKind::ArrayMove(m) => {
            extend_range_reads(&mut touched, &m.range);
            [m.dst.reads_local_under_casts(), None]
        }
        _ => return None,
    };
    touched.extend(roots.into_iter().flatten());
    Some(touched)
}

/// Add every local both bounds of `range` read: the range is evaluated once by
/// the bulk op, so a sibling write to one of them changes its extent.
fn extend_range_reads(touched: &mut HashSet<LocalId>, range: &HirRangeBinary) {
    for bound in [&range.lo, &range.hi] {
        touched.extend(bound.local_reads());
    }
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
    use axle_hir_core::ids::HirNodeId;
    use axle_hir_core::ops::ArithOp;
    use axle_hir_core::stamp::Stamped;
    use axle_hir_core::ty::{HirType, ScalarSignedness};
    use axle_hir_core::verdict::FillElision;
    use axle_hir_core::verdict::{
        AccessBytes, BoundsCheckPolicy, HirAllocStrategy, HirLenSource, IndexSignedness,
    };

    use axle_hir::expr::{HirArithBinary, HirAssignExpr, HirIndexExpr, HirRangeBinary};
    use axle_hir::stmt::HirVariableDecl;

    use std::collections::HashMap;

    use super::super::alias::AliasMap;
    use super::*;

    /// [`try_peel`] over a loop with induction `induction` and range `range`.
    fn peel(
        induction: LocalId,
        range: &HirRangeBinary,
        body: &HirBlock,
        facts: &BodyFacts<'_>,
    ) -> Option<(HirStmt, HirBlock)> {
        let lp = NormalisedLoop {
            induction,
            range,
            span: sp(),
        };
        try_peel(lp, body, facts)
    }

    fn sp() -> Span {
        Span::new(0, 1)
    }

    /// A `LocalId → element-count` proof map covering every buffer local
    /// these tests use (0 and 4), sized generously (16) so both the
    /// `0..8` fills and the `a[i] = a[i + 1]` shift — whose source reaches
    /// index 8 — are provably in range. Mirrors what
    /// `axle_sema_facts::place::counts::BufferCounts::trusted` builds.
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
        fill_stmt_of(HirType::I32, dst_id, idx_id, value)
    }

    /// A fill of a one-byte buffer, the element width a runtime fill value
    /// reaches (`FillByte::Runtime`).
    fn fill_byte_stmt(dst_id: u32, idx_id: u32, value: HirExpr) -> HirStmt {
        fill_stmt_of(HirType::I8, dst_id, idx_id, value)
    }

    fn fill_stmt_of(elem: HirType, dst_id: u32, idx_id: u32, value: HirExpr) -> HirStmt {
        HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(
                HirNodeId::new(0),
                sp(),
                HirType::Unit,
                HirExprKind::Assign(HirAssignExpr {
                    target: HirLValue::Index {
                        receiver: Box::new(local(dst_id, HirType::HeapOwned(Box::new(elem)))),
                        idx: Box::new(local(idx_id, HirType::I64)),
                        idx_signedness: IndexSignedness::default(),
                        check: Stamped::conservative(BoundsCheckPolicy::Checked),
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

    /// `dst[i] = src[i]` — the copy idiom, whose dynamic range is admitted with
    /// checked bounds (unlike a fill, which the static-count gate refuses).
    fn copy_stmt(dst_id: u32, src_id: u32, idx_id: u32) -> HirStmt {
        let receiver = |id: u32| local(id, HirType::HeapOwned(Box::new(HirType::I32)));
        HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(
                HirNodeId::new(0),
                sp(),
                HirType::Unit,
                HirExprKind::Assign(HirAssignExpr {
                    target: HirLValue::Index {
                        receiver: Box::new(receiver(dst_id)),
                        idx: Box::new(local(idx_id, HirType::I64)),
                        idx_signedness: IndexSignedness::default(),
                        check: Stamped::conservative(BoundsCheckPolicy::Checked),
                        len_source: HirLenSource::Unknown,
                        bytes: AccessBytes::default(),
                    },
                    value: Box::new(HirExpr::new(
                        HirNodeId::new(0),
                        sp(),
                        HirType::I32,
                        HirExprKind::Index(HirIndexExpr {
                            receiver: Box::new(receiver(src_id)),
                            idx: Box::new(local(idx_id, HirType::I64)),
                            idx_signedness: IndexSignedness::default(),
                            check: Stamped::conservative(BoundsCheckPolicy::Checked),
                            len_source: HirLenSource::Unknown,
                            bytes: AccessBytes::default(),
                        }),
                    )),
                }),
            )),
            sp(),
        )
    }

    /// The two fresh buffers `copy_stmt`'s copy is between, as the alias map the
    /// distinctness proof reads.
    fn distinct_buffers() -> AliasMap {
        let fresh = |id: u32| {
            HirStmt::new(
                HirStmtKind::VariableDecl(HirVariableDecl {
                    local: LocalId::new(id),
                    name: format!("b{id}"),
                    ty: HirType::HeapOwned(Box::new(HirType::I32)),
                    init: Some(HirExpr::new(
                        HirNodeId::new(0),
                        sp(),
                        HirType::HeapOwned(Box::new(HirType::I32)),
                        HirExprKind::ArrayRepeat {
                            value: Box::new(int_lit(0)),
                            count: Box::new(int_lit(16)),
                            fill_elision: FillElision::Written,
                            strategy: HirAllocStrategy::default(),
                            fill_byte: None,
                            headered: false,
                            count_proof: Default::default(),
                            data_init: Default::default(),
                        },
                    )),
                    mutability: Mutability::Mutable,
                }),
                sp(),
            )
        };
        AliasMap::build(&HirBlock::new(vec![fresh(0), fresh(3)], sp()))
    }

    fn range8() -> HirRangeBinary {
        HirRangeBinary {
            inclusive: false,
            lo: Box::new(int_lit(0)),
            hi: Box::new(int_lit(8)),
            signedness: Default::default(),
        }
    }

    /// `0..bound` for a bound held in a local, the shape a sibling can move.
    fn range_to(bound: u32) -> HirRangeBinary {
        HirRangeBinary {
            inclusive: false,
            lo: Box::new(int_lit(0)),
            hi: Box::new(local(bound, HirType::I64)),
            signedness: Default::default(),
        }
    }

    /// A fill statement alongside an independent counter update peels
    /// into the `ArrayFill` plus a one-statement residual body.
    #[test]
    fn test_try_peel_independent_counter_peels_the_fill() {
        let body = HirBlock::new(vec![fill_stmt(0, 1, int_lit(0)), counter_incr(2)], sp());
        let aliases = AliasMap::build(&HirBlock::new(vec![], sp()));
        let (bulk, residual) = peel(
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
        assert!(peel(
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
        assert!(peel(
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
        assert!(peel(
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
                            check: Stamped::conservative(BoundsCheckPolicy::Checked),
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
        assert!(peel(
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
        assert!(peel(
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
                check: Stamped::conservative(BoundsCheckPolicy::Checked),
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
            peel(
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
            HirStmtKind::If(axle_hir::stmt::HirIfStmt {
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
        assert!(peel(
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
                        fill_elision: FillElision::Written,
                        strategy: HirAllocStrategy::default(),
                        fill_byte: None,
                        headered: false,
                        count_proof: Default::default(),
                        data_init: Default::default(),
                    },
                )),
                mutability: Mutability::Mutable,
            }),
            sp(),
        );
        let body = HirBlock::new(vec![fill_stmt(0, 1, int_lit(0)), alloc_decl], sp());
        let aliases = AliasMap::build(&HirBlock::new(vec![], sp()));
        assert!(peel(
            LocalId::new(1),
            &range8(),
            &body,
            &BodyFacts::of(&aliases, &counts(), &HashSet::new())
        )
        .is_none());
    }

    /// `a[i] = v; v = v + 1;` — the fill value is evaluated once by the peeled
    /// op and per iteration by the source loop. A sibling that rebinds `v`
    /// turns a gradient into a single repeated value, so the peel must decline.
    #[test]
    fn test_try_peel_fill_value_written_by_a_sibling_is_rejected() {
        let body = HirBlock::new(
            vec![fill_byte_stmt(0, 1, local(2, HirType::I8)), counter_incr(2)],
            sp(),
        );
        let aliases = AliasMap::build(&HirBlock::new(vec![], sp()));
        assert!(peel(
            LocalId::new(1),
            &range8(),
            &body,
            &BodyFacts::of(&aliases, &counts(), &HashSet::new())
        )
        .is_none());
    }

    /// The control: the same sibling writing an unrelated local leaves the fill
    /// value alone, and the peel stands.
    #[test]
    fn test_try_peel_fill_value_untouched_by_a_sibling_still_peels() {
        let body = HirBlock::new(
            vec![fill_byte_stmt(0, 1, local(7, HirType::I8)), counter_incr(2)],
            sp(),
        );
        let aliases = AliasMap::build(&HirBlock::new(vec![], sp()));
        assert!(peel(
            LocalId::new(1),
            &range8(),
            &body,
            &BodyFacts::of(&aliases, &counts(), &HashSet::new())
        )
        .is_some());
    }

    /// `for (i = 0; i < n; i++) { dst[i] = src[i]; n = n - 1; }` — the residual
    /// loop re-evaluates `n`, the peeled `memcpy` evaluates its range once. A
    /// sibling that moves the bound must decline the peel.
    #[test]
    fn test_try_peel_range_bound_written_by_a_sibling_is_rejected() {
        let body = HirBlock::new(vec![copy_stmt(0, 3, 1), counter_incr(4)], sp());
        let aliases = distinct_buffers();
        assert!(peel(
            LocalId::new(1),
            &range_to(4),
            &body,
            &BodyFacts::of(&aliases, &counts(), &HashSet::new())
        )
        .is_none());
    }

    /// The control: a moving bound is not by itself a refusal — only a sibling
    /// that writes that same local is.
    #[test]
    fn test_try_peel_range_bound_untouched_by_a_sibling_still_peels() {
        let body = HirBlock::new(vec![copy_stmt(0, 3, 1), counter_incr(2)], sp());
        let aliases = distinct_buffers();
        assert!(peel(
            LocalId::new(1),
            &range_to(4),
            &body,
            &BodyFacts::of(&aliases, &counts(), &HashSet::new())
        )
        .is_some());
    }

    /// A sibling that rewrites the induction variable would move the index the
    /// peeled op covers the range with; the same sibling on an independent counter
    /// is the control.
    #[test]
    fn test_try_peel_sibling_writing_the_induction_is_rejected() {
        let aliases = AliasMap::build(&HirBlock::new(vec![], sp()));
        let rewrites_induction =
            HirBlock::new(vec![fill_stmt(0, 1, int_lit(0)), counter_incr(1)], sp());
        assert!(
            peel(
                LocalId::new(1),
                &range8(),
                &rewrites_induction,
                &BodyFacts::of(&aliases, &counts(), &HashSet::new())
            )
            .is_none(),
            "a sibling that writes the induction must block the peel"
        );
        let independent = HirBlock::new(vec![fill_stmt(0, 1, int_lit(0)), counter_incr(2)], sp());
        assert!(
            peel(
                LocalId::new(1),
                &range8(),
                &independent,
                &BodyFacts::of(&aliases, &counts(), &HashSet::new())
            )
            .is_some(),
            "an independent counter is the control"
        );
    }

    /// A sibling that rebinds the copy's source local changes which buffer the
    /// peeled memcpy reads; the residual loop would read the rebound one. A sibling
    /// writing an unrelated local is the control.
    #[test]
    fn test_try_peel_copy_source_rebound_by_a_sibling_is_rejected() {
        let aliases = distinct_buffers();
        let rebinds_source = HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(
                HirNodeId::new(0),
                sp(),
                HirType::Unit,
                HirExprKind::Assign(HirAssignExpr {
                    target: HirLValue::Local(LocalId::new(3)),
                    value: Box::new(local(5, HirType::HeapOwned(Box::new(HirType::I32)))),
                }),
            )),
            sp(),
        );
        let rebinds = HirBlock::new(vec![copy_stmt(0, 3, 1), rebinds_source], sp());
        assert!(
            peel(
                LocalId::new(1),
                &range8(),
                &rebinds,
                &BodyFacts::of(&aliases, &counts(), &HashSet::new())
            )
            .is_none(),
            "a sibling rebinding the copy's source must block the peel"
        );
        let control = HirBlock::new(vec![copy_stmt(0, 3, 1), counter_incr(2)], sp());
        assert!(
            peel(
                LocalId::new(1),
                &range8(),
                &control,
                &BodyFacts::of(&aliases, &counts(), &HashSet::new())
            )
            .is_some(),
            "an unrelated sibling leaves the copy peelable"
        );
    }
}
