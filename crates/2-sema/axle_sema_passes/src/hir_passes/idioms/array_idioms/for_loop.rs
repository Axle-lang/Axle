//! C-style `for (init; cond; update) { body }` → memset / memcpy /
//! memmove idiom.
//!
//! A counted C-style loop is normalised to the **same** `(LocalId,
//! HirRangeBinary)` couple its `for i of lo..hi` twin produces, then fed
//! to the shared [`super::recognise::recognise_fill_or_copy`] body matcher. Only the
//! canonical ascending, unit-step shape qualifies:
//!
//!   * `init` — `let i = lo` (or `i = lo`) binds the induction to `lo`;
//!   * `cond` — `i < hi` (exclusive) or `i <= hi` (inclusive), with the
//!     induction on the left;
//!   * `update` — a unit ascending increment of `i` (`i++`, `i += 1`, or
//!     `i = i + 1`), read by the step reader the loop facts share;
//!   * `body` — writes `i` nowhere: the header's step is the only one, so the
//!     loop visits every index of the range, as the bulk operation does.
//!
//! The bounds `lo` / `hi` must be hoistable — neither may read the
//! induction variable, so the derived range is loop-invariant exactly
//! like a `for-of` range. Any descending compare, non-unit step, missing
//! clause, or induction-dependent bound leaves the `ForLoop` untouched.
//!
//! A body carrying other, independent statements alongside the idiom goes
//! through [`super::fission::try_peel`], exactly as the `for-of` path does —
//! see the module-level fission section in `super`.

use axle_hir_core::ids::LocalId;
use axle_hir_core::ops::CmpOp;
use axle_hir_core::verdict::RangeSignedness;

use axle_hir::expr::{HirExpr, HirExprKind, HirRangeBinary};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind, HirVariableDecl};

use axle_sema_facts::loops::counted::{step_delta, writes_to};

use super::recognise::NormalisedLoop;
use super::{fission, recognise, BodyFacts};

/// Rewrite a counted C-style `for` whose body matches the fill / copy
/// idiom into an `ArrayFill` / `ArrayCopy` (a single-statement body) or
/// a peeled bulk op plus a residual `for` (a fissionable multi-statement
/// body). `None` when the header is not the ascending unit-step shape,
/// or the body matches neither directly nor via fission. Delegates the
/// body recognition to [`super::recognise::recognise_fill_or_copy`] /
/// [`super::fission::try_peel`].
pub(super) fn try_rewrite_for_loop(stmt: &HirStmt, facts: &BodyFacts<'_>) -> Option<Vec<HirStmt>> {
    let HirStmtKind::ForLoop(for_loop) = &stmt.kind else {
        return None;
    };
    let (induction, lo) = init_induction_lo(for_loop.init.as_deref()?)?;
    let (hi, inclusive) = condition_hi(for_loop.condition.as_ref()?, induction)?;
    if step_delta(for_loop.update.as_ref()?, induction) != Some(1)
        || body_writes(induction, &for_loop.body)
    {
        return None;
    }
    // The bounds must be hoistable to the preheader — a bound that reads
    // the induction variable would change each iteration, so the derived
    // range would not be the loop-invariant `lo..hi` the idiom needs.
    if super::references_local(lo, induction) || super::references_local(hi, induction) {
        return None;
    }
    let range = HirRangeBinary {
        inclusive,
        lo: Box::new(lo.clone()),
        hi: Box::new(hi.clone()),
        signedness: RangeSignedness::default(),
    };
    let lp = NormalisedLoop {
        induction,
        range: &range,
        span: stmt.span,
    };
    if let Some(one) = recognise::recognise_fill_or_copy(lp, &for_loop.body, facts) {
        return Some(vec![one]);
    }
    let (bulk, residual) = fission::try_peel(lp, &for_loop.body, facts)?;
    let mut residual_for_loop = for_loop.clone();
    residual_for_loop.body = residual;
    Some(vec![
        bulk,
        HirStmt::new(HirStmtKind::ForLoop(residual_for_loop), stmt.span),
    ])
}

/// Extract `(induction, lo)` from the loop's `init` clause: either
/// `let i = lo` (a fresh binding) or `i = lo` (a rebind of an existing
/// local). Any other init shape (no initialiser, a non-local target)
/// disqualifies the loop.
fn init_induction_lo(init: &HirStmt) -> Option<(LocalId, &HirExpr)> {
    match &init.kind {
        HirStmtKind::VariableDecl(HirVariableDecl { local, init, .. }) => {
            init.as_ref().map(|lo| (*local, lo))
        }
        HirStmtKind::Expression(e) => match &e.kind {
            HirExprKind::Assign(a) => Some((a.target.as_local()?, a.value.as_ref())),
            _ => None,
        },
        _ => None,
    }
}

/// Extract `(hi, inclusive)` from a `i < hi` / `i <= hi` condition with
/// the induction variable on the left. Descending (`>` / `>=`) and
/// non-order (`==` / `!=`) compares are not the counted ascending shape.
fn condition_hi(cond: &HirExpr, induction: LocalId) -> Option<(&HirExpr, bool)> {
    let HirExprKind::CmpBinary(c) = &cond.kind else {
        return None;
    };
    if !c.lhs.is_local(induction) {
        return None;
    }
    match c.op {
        CmpOp::Less => Some((c.rhs.as_ref(), false)),
        CmpOp::LessEq => Some((c.rhs.as_ref(), true)),
        CmpOp::Greater | CmpOp::GreaterEq | CmpOp::Eq | CmpOp::NotEq => None,
    }
}

/// Whether the body writes the induction anywhere, its tail included.
fn body_writes(induction: LocalId, body: &HirBlock) -> bool {
    let tail: Vec<&HirExpr> = body.result.as_deref().into_iter().collect();
    writes_to(induction, &body.stmts, &tail) != 0
}

#[cfg(test)]
mod tests {
    use axle_hir_core::verdict::FillElision;
    use std::collections::{HashMap, HashSet};

    use axle_common::Mutability;
    use axle_diagnostics::Span;
    use axle_hir_core::ids::HirNodeId;
    use axle_hir_core::ops::{ArithOp, IncDecOp};
    use axle_hir_core::stamp::Stamped;
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::{AccessBytes, BoundsCheckPolicy, HirLenSource, IndexSignedness};

    use axle_hir::expr::{
        HirArithBinary, HirAssignExpr, HirCmpBinary, HirIncDecExpr, HirIndexExpr, HirLValue,
    };
    use axle_hir::stmt::{FillByte, HirForLoopStmt};

    use super::super::alias::AliasMap;
    use super::*;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn e(kind: HirExprKind, ty: HirType) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), sp(), ty, kind)
    }

    fn int_lit(v: i128) -> HirExpr {
        e(HirExprKind::IntLiteral(v), HirType::I64)
    }

    fn local(id: u32, ty: HirType) -> HirExpr {
        e(HirExprKind::Local(LocalId::new(id)), ty)
    }

    /// `let i = 0` init binding the induction to `0`.
    fn init_let(i: u32) -> HirStmt {
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(i),
                name: format!("i{i}"),
                ty: HirType::I64,
                init: Some(int_lit(0)),
                mutability: Mutability::Mutable,
            }),
            sp(),
        )
    }

    /// `i < hi` condition (exclusive) with `hi` an `i64` literal.
    fn cond_lt(i: u32, hi: i128) -> HirExpr {
        e(
            HirExprKind::CmpBinary(HirCmpBinary {
                op: CmpOp::Less,
                lhs: Box::new(local(i, HirType::I64)),
                rhs: Box::new(int_lit(hi)),
                unified_ty: HirType::I64,
                signedness: Default::default(),
            }),
            HirType::Bool,
        )
    }

    /// `i++` post-increment update.
    fn update_inc(i: u32) -> HirExpr {
        e(
            HirExprKind::IncDec(HirIncDecExpr {
                exactness: Default::default(),
                target: HirLValue::Local(LocalId::new(i)),
                op: IncDecOp::PostInc,
            }),
            HirType::I64,
        )
    }

    /// `a[i] = value` store over an `i8` buffer local `a` (id 0).
    fn store_i8(idx: u32, value: HirExpr) -> HirStmt {
        HirStmt::new(
            HirStmtKind::Expression(e(
                HirExprKind::Assign(HirAssignExpr {
                    target: HirLValue::Index {
                        receiver: Box::new(local(0, HirType::HeapOwned(Box::new(HirType::I8)))),
                        idx: Box::new(local(idx, HirType::I64)),
                        idx_signedness: IndexSignedness::default(),
                        check: Stamped::conservative(BoundsCheckPolicy::Checked),
                        len_source: HirLenSource::Unknown,
                        bytes: AccessBytes::default(),
                    },
                    value: Box::new(value),
                }),
                HirType::Unit,
            )),
            sp(),
        )
    }

    fn for_loop(init: HirStmt, cond: HirExpr, update: HirExpr, body: HirStmt) -> HirStmt {
        for_loop_multi_stmt(init, cond, update, vec![body])
    }

    fn for_loop_multi_stmt(
        init: HirStmt,
        cond: HirExpr,
        update: HirExpr,
        body: Vec<HirStmt>,
    ) -> HirStmt {
        HirStmt::new(
            HirStmtKind::ForLoop(HirForLoopStmt {
                init: Some(Box::new(init)),
                condition: Some(cond),
                update: Some(update),
                body: HirBlock::new(body, sp()),
                meta: Default::default(),
                bounds_prechecks: Vec::new(),
            }),
            sp(),
        )
    }

    fn no_aliases() -> AliasMap {
        AliasMap::build(&HirBlock::new(vec![], sp()))
    }

    /// Shaped like the map `axle_sema_facts::place::counts::BufferCounts::trusted`
    /// builds for a binding the body never re-binds.
    fn counts(pairs: &[(u32, u64)]) -> HashMap<LocalId, u64> {
        pairs
            .iter()
            .map(|(id, n)| (LocalId::new(*id), *n))
            .collect()
    }

    /// `for (i = 0; i < 8; i++) { a[i] = 0 }` over an `i8` buffer rewrites
    /// to a constant-zero `ArrayFill` — the C-style header normalises to
    /// the same range the `for-of` idiom recognises.
    #[test]
    fn test_c_style_zero_fill_rewrites_to_array_fill() {
        let body = store_i8(1, e(HirExprKind::IntLiteral(0), HirType::I8));
        let stmt = for_loop(init_let(1), cond_lt(1, 8), update_inc(1), body);
        let mut rewritten = try_rewrite_for_loop(
            &stmt,
            &BodyFacts::of(&no_aliases(), &counts(&[(0, 8)]), &HashSet::new()),
        )
        .expect("C-style fill must rewrite");
        assert_eq!(rewritten.len(), 1, "single-statement body: one replacement");
        let HirStmtKind::ArrayFill(fill) = rewritten.remove(0).kind else {
            panic!("expected ArrayFill");
        };
        assert!(matches!(fill.fill_byte, FillByte::Const(0)));
    }

    /// A runtime, loop-invariant `i8` byte in a C-style loop takes the
    /// `FillByte::Runtime` memset path.
    #[test]
    fn test_c_style_runtime_byte_fill_rewrites_to_runtime_fill() {
        let body = store_i8(1, local(2, HirType::I8));
        let stmt = for_loop(init_let(1), cond_lt(1, 8), update_inc(1), body);
        let mut rewritten = try_rewrite_for_loop(
            &stmt,
            &BodyFacts::of(&no_aliases(), &counts(&[(0, 8)]), &HashSet::new()),
        )
        .expect("C-style runtime fill must rewrite");
        assert_eq!(rewritten.len(), 1, "single-statement body: one replacement");
        let HirStmtKind::ArrayFill(fill) = rewritten.remove(0).kind else {
            panic!("expected ArrayFill");
        };
        assert!(matches!(fill.fill_byte, FillByte::Runtime(_)));
    }

    /// A descending compare (`i > 0`) is not the ascending counted shape,
    /// so the loop is left untouched.
    #[test]
    fn test_c_style_descending_condition_is_not_rewritten() {
        let cond = e(
            HirExprKind::CmpBinary(HirCmpBinary {
                op: CmpOp::Greater,
                lhs: Box::new(local(1, HirType::I64)),
                rhs: Box::new(int_lit(0)),
                unified_ty: HirType::I64,
                signedness: Default::default(),
            }),
            HirType::Bool,
        );
        let body = store_i8(1, e(HirExprKind::IntLiteral(0), HirType::I8));
        let stmt = for_loop(init_let(1), cond, update_inc(1), body);
        assert!(
            try_rewrite_for_loop(
                &stmt,
                &BodyFacts::of(&no_aliases(), &counts(&[(0, 8)]), &HashSet::new())
            )
            .is_none(),
            "a descending C-style loop must not become a memset"
        );
    }

    /// A non-unit step (`i = i + 2`) is not the unit ascending shape.
    #[test]
    fn test_c_style_non_unit_step_is_not_rewritten() {
        let update = e(
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(LocalId::new(1)),
                value: Box::new(e(
                    HirExprKind::ArithBinary(HirArithBinary {
                        div: Default::default(),
                        op: ArithOp::Add,
                        lhs: Box::new(local(1, HirType::I64)),
                        rhs: Box::new(int_lit(2)),
                        unified_ty: HirType::I64,
                        signedness: Default::default(),
                        exactness: Default::default(),
                    }),
                    HirType::I64,
                )),
            }),
            HirType::I64,
        );
        let body = store_i8(1, e(HirExprKind::IntLiteral(0), HirType::I8));
        let stmt = for_loop(init_let(1), cond_lt(1, 8), update, body);
        assert!(
            try_rewrite_for_loop(
                &stmt,
                &BodyFacts::of(&no_aliases(), &counts(&[(0, 8)]), &HashSet::new())
            )
            .is_none(),
            "a non-unit-step C-style loop must not become a memset"
        );
    }

    /// A bound that reads the induction variable (`i < i + 5`) is not
    /// hoistable, so the loop is left as-is.
    #[test]
    fn test_c_style_induction_dependent_bound_is_not_rewritten() {
        let hi = e(
            HirExprKind::ArithBinary(HirArithBinary {
                div: Default::default(),
                op: ArithOp::Add,
                lhs: Box::new(local(1, HirType::I64)),
                rhs: Box::new(int_lit(5)),
                unified_ty: HirType::I64,
                signedness: Default::default(),
                exactness: Default::default(),
            }),
            HirType::I64,
        );
        let cond = e(
            HirExprKind::CmpBinary(HirCmpBinary {
                op: CmpOp::Less,
                lhs: Box::new(local(1, HirType::I64)),
                rhs: Box::new(hi),
                unified_ty: HirType::I64,
                signedness: Default::default(),
            }),
            HirType::Bool,
        );
        let body = store_i8(1, e(HirExprKind::IntLiteral(0), HirType::I8));
        let stmt = for_loop(init_let(1), cond, update_inc(1), body);
        assert!(
            try_rewrite_for_loop(
                &stmt,
                &BodyFacts::of(&no_aliases(), &counts(&[(0, 8)]), &HashSet::new())
            )
            .is_none(),
            "a loop whose bound reads the induction var must not be rewritten"
        );
    }

    /// `for (i = 0; i < 8; i++) { dst[i] = src[i] }` between two distinct
    /// fresh buffers rewrites to an `ArrayCopy` — the copy body matcher is
    /// reached through the same normalised range.
    #[test]
    fn test_c_style_copy_between_distinct_buffers_rewrites() {
        use axle_hir_core::stamp::Stamped;
        use axle_hir_core::verdict::HirAllocStrategy;

        use axle_hir::stmt::HirVariableDecl as VDecl;
        // Two fresh `i8[8]` buffers (locals 0 and 3) so the alias map
        // proves them distinct.
        let fresh = |id: u32| {
            HirStmt::new(
                HirStmtKind::VariableDecl(VDecl {
                    local: LocalId::new(id),
                    name: format!("b{id}"),
                    ty: HirType::HeapOwned(Box::new(HirType::I8)),
                    init: Some(e(
                        HirExprKind::ArrayRepeat {
                            value: Box::new(e(HirExprKind::IntLiteral(0), HirType::I8)),
                            count: Box::new(int_lit(8)),
                            fill_elision: FillElision::Written,
                            strategy: HirAllocStrategy::default(),
                            fill_byte: None,
                            headered: false,
                            count_proof: Default::default(),
                            data_init: Default::default(),
                        },
                        HirType::HeapOwned(Box::new(HirType::I8)),
                    )),
                    mutability: Mutability::Mutable,
                }),
                sp(),
            )
        };
        let src_load = e(
            HirExprKind::Index(HirIndexExpr {
                receiver: Box::new(local(3, HirType::HeapOwned(Box::new(HirType::I8)))),
                idx: Box::new(local(1, HirType::I64)),
                idx_signedness: IndexSignedness::default(),
                check: Stamped::conservative(BoundsCheckPolicy::Checked),
                len_source: HirLenSource::Unknown,
                bytes: AccessBytes::default(),
            }),
            HirType::I8,
        );
        let body = store_i8(1, src_load);
        let loop_stmt = for_loop(init_let(1), cond_lt(1, 8), update_inc(1), body);
        let block = HirBlock::new(vec![fresh(0), fresh(3), loop_stmt.clone()], sp());
        let aliases = AliasMap::build(&block);
        let mut rewritten = try_rewrite_for_loop(
            &loop_stmt,
            &BodyFacts::of(&aliases, &counts(&[(0, 8), (3, 8)]), &HashSet::new()),
        )
        .expect("distinct-buffer copy must rewrite");
        assert_eq!(rewritten.len(), 1, "single-statement body: one replacement");
        assert!(matches!(
            rewritten.remove(0).kind,
            HirStmtKind::ArrayCopy(_)
        ));
    }

    /// `for (i = 0; i < 8; i++) { a[i] = 0; count = count + 1; }` — a
    /// fill idiom sharing its C-style loop body with an independent
    /// counter update — fissions into the `ArrayFill` plus a residual
    /// `for` carrying only the counter update.
    #[test]
    fn test_c_style_multi_stmt_fill_with_independent_counter_fissions() {
        let counter = e(
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(LocalId::new(2)),
                value: Box::new(e(
                    HirExprKind::ArithBinary(HirArithBinary {
                        div: Default::default(),
                        op: ArithOp::Add,
                        lhs: Box::new(local(2, HirType::I32)),
                        rhs: Box::new(int_lit(1)),
                        unified_ty: HirType::I32,
                        signedness: Default::default(),
                        exactness: Default::default(),
                    }),
                    HirType::I32,
                )),
            }),
            HirType::Unit,
        );
        let counter_stmt = HirStmt::new(HirStmtKind::Expression(counter), sp());
        let body = store_i8(1, e(HirExprKind::IntLiteral(0), HirType::I8));
        let stmt = for_loop_multi_stmt(
            init_let(1),
            cond_lt(1, 8),
            update_inc(1),
            vec![body, counter_stmt],
        );
        let rewritten = try_rewrite_for_loop(
            &stmt,
            &BodyFacts::of(&no_aliases(), &counts(&[(0, 8)]), &HashSet::new()),
        )
        .expect("independent counter must fission");
        assert_eq!(rewritten.len(), 2, "peeled bulk op + residual loop");
        assert!(matches!(rewritten[0].kind, HirStmtKind::ArrayFill(_)));
        let HirStmtKind::ForLoop(residual) = &rewritten[1].kind else {
            panic!("expected the residual loop to stay a C-style for");
        };
        assert_eq!(
            residual.body.stmts.len(),
            1,
            "the fill statement is peeled out of the residual body"
        );
    }

    /// `a[idx] = value` over the buffer local `a` (id 0) of element type `elem`.
    fn store_of(elem: HirType, idx: u32, value: HirExpr) -> HirStmt {
        HirStmt::new(
            HirStmtKind::Expression(e(
                HirExprKind::Assign(HirAssignExpr {
                    target: HirLValue::Index {
                        receiver: Box::new(local(0, HirType::HeapOwned(Box::new(elem)))),
                        idx: Box::new(local(idx, HirType::I64)),
                        idx_signedness: IndexSignedness::default(),
                        check: Stamped::conservative(BoundsCheckPolicy::Checked),
                        len_source: HirLenSource::Unknown,
                        bytes: AccessBytes::default(),
                    },
                    value: Box::new(value),
                }),
                HirType::Unit,
            )),
            sp(),
        )
    }

    /// `let i = lo` binding the induction to an arbitrary lower bound.
    fn init_at(i: u32, lo: HirExpr) -> HirStmt {
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(i),
                name: format!("i{i}"),
                ty: HirType::I64,
                init: Some(lo),
                mutability: Mutability::Mutable,
            }),
            sp(),
        )
    }

    /// `i <= hi` condition (inclusive) with `hi` an `i64` literal.
    fn cond_le(i: u32, hi: i128) -> HirExpr {
        e(
            HirExprKind::CmpBinary(HirCmpBinary {
                op: CmpOp::LessEq,
                lhs: Box::new(local(i, HirType::I64)),
                rhs: Box::new(int_lit(hi)),
                unified_ty: HirType::I64,
                signedness: Default::default(),
            }),
            HirType::Bool,
        )
    }

    /// `dst[dst_idx] = src[src_idx]` over the `i8` buffers `dst` and `src`.
    fn copy_i8_with(dst: u32, dst_idx: HirExpr, src: u32, src_idx: HirExpr) -> HirStmt {
        let buffer = |id: u32| local(id, HirType::HeapOwned(Box::new(HirType::I8)));
        let read = e(
            HirExprKind::Index(HirIndexExpr {
                receiver: Box::new(buffer(src)),
                idx: Box::new(src_idx),
                idx_signedness: IndexSignedness::default(),
                check: Stamped::conservative(BoundsCheckPolicy::Checked),
                len_source: HirLenSource::Unknown,
                bytes: AccessBytes::default(),
            }),
            HirType::I8,
        );
        HirStmt::new(
            HirStmtKind::Expression(e(
                HirExprKind::Assign(HirAssignExpr {
                    target: HirLValue::Index {
                        receiver: Box::new(buffer(dst)),
                        idx: Box::new(dst_idx),
                        idx_signedness: IndexSignedness::default(),
                        check: Stamped::conservative(BoundsCheckPolicy::Checked),
                        len_source: HirLenSource::Unknown,
                        bytes: AccessBytes::default(),
                    },
                    value: Box::new(read),
                }),
                HirType::Unit,
            )),
            sp(),
        )
    }

    /// `i + 1` over the `i64` induction local `i`.
    fn successor_of(i: u32) -> HirExpr {
        e(
            HirExprKind::ArithBinary(HirArithBinary {
                div: Default::default(),
                op: ArithOp::Add,
                lhs: Box::new(local(i, HirType::I64)),
                rhs: Box::new(int_lit(1)),
                unified_ty: HirType::I64,
                signedness: Default::default(),
                exactness: Default::default(),
            }),
            HirType::I64,
        )
    }

    /// Two fresh `i8[8]` buffers with the given ids, the alias facts that prove
    /// them distinct.
    fn fresh_i8_buffers(ids: &[u32]) -> AliasMap {
        let decls: Vec<HirStmt> = ids
            .iter()
            .map(|&id| {
                HirStmt::new(
                    HirStmtKind::VariableDecl(HirVariableDecl {
                        local: LocalId::new(id),
                        name: format!("b{id}"),
                        ty: HirType::HeapOwned(Box::new(HirType::I8)),
                        init: Some(e(
                            HirExprKind::ArrayRepeat {
                                value: Box::new(e(HirExprKind::IntLiteral(0), HirType::I8)),
                                count: Box::new(int_lit(8)),
                                fill_elision: FillElision::Written,
                                strategy: axle_hir_core::verdict::HirAllocStrategy::default(),
                                fill_byte: None,
                                headered: false,
                                count_proof: Default::default(),
                                data_init: Default::default(),
                            },
                            HirType::HeapOwned(Box::new(HirType::I8)),
                        )),
                        mutability: Mutability::Mutable,
                    }),
                    sp(),
                )
            })
            .collect();
        AliasMap::build(&HirBlock::new(decls, sp()))
    }

    /// A fill from a runtime start has no proven lower bound, so the memset could
    /// begin below the buffer and the loop stays; the literal start is the control.
    #[test]
    fn test_c_style_fill_from_a_runtime_start_is_not_rewritten() {
        let runtime_start = for_loop(
            init_at(1, local(2, HirType::I64)),
            cond_lt(1, 8),
            update_inc(1),
            store_of(HirType::I8, 1, e(HirExprKind::IntLiteral(0), HirType::I8)),
        );
        assert!(
            try_rewrite_for_loop(
                &runtime_start,
                &BodyFacts::of(&no_aliases(), &counts(&[(0, 8)]), &HashSet::new())
            )
            .is_none(),
            "a runtime lower bound cannot be proven in range"
        );
        let literal_start = for_loop(
            init_at(1, int_lit(0)),
            cond_lt(1, 8),
            update_inc(1),
            store_of(HirType::I8, 1, e(HirExprKind::IntLiteral(0), HirType::I8)),
        );
        assert!(
            try_rewrite_for_loop(
                &literal_start,
                &BodyFacts::of(&no_aliases(), &counts(&[(0, 8)]), &HashSet::new())
            )
            .is_some(),
            "the same loop from a literal start is a memset"
        );
    }

    /// A fill over `0..8` into a four-slot buffer would write past its end, so the
    /// bound proof refuses it; the eight-slot buffer is the control.
    #[test]
    fn test_c_style_fill_over_a_buffer_smaller_than_its_range_is_not_rewritten() {
        let stmt = for_loop(
            init_let(1),
            cond_lt(1, 8),
            update_inc(1),
            store_i8(1, e(HirExprKind::IntLiteral(0), HirType::I8)),
        );
        assert!(
            try_rewrite_for_loop(
                &stmt,
                &BodyFacts::of(&no_aliases(), &counts(&[(0, 8)]), &HashSet::new())
            )
            .is_some(),
            "the eight-slot buffer covers the range"
        );
        assert!(
            try_rewrite_for_loop(
                &stmt,
                &BodyFacts::of(&no_aliases(), &counts(&[(0, 4)]), &HashSet::new())
            )
            .is_none(),
            "a four-slot buffer cannot take a memset over 0..8"
        );
    }

    /// `i <= 8` over an eight-slot buffer touches slot 8, one past the end; the
    /// inclusive bound must count that slot. `i <= 7` is the control.
    #[test]
    fn test_c_style_inclusive_bound_one_past_the_buffer_is_not_rewritten() {
        let within = for_loop(
            init_let(1),
            cond_le(1, 7),
            update_inc(1),
            store_i8(1, e(HirExprKind::IntLiteral(0), HirType::I8)),
        );
        assert!(
            try_rewrite_for_loop(
                &within,
                &BodyFacts::of(&no_aliases(), &counts(&[(0, 8)]), &HashSet::new())
            )
            .is_some(),
            "`i <= 7` over eight slots is a memset"
        );
        let past_end = for_loop(
            init_let(1),
            cond_le(1, 8),
            update_inc(1),
            store_i8(1, e(HirExprKind::IntLiteral(0), HirType::I8)),
        );
        assert!(
            try_rewrite_for_loop(
                &past_end,
                &BodyFacts::of(&no_aliases(), &counts(&[(0, 8)]), &HashSet::new())
            )
            .is_none(),
            "`i <= 8` writes slot 8 of an eight-slot buffer"
        );
    }

    /// `for (i = 5; i < 3; i++)` runs no iterations; a memset over the reversed
    /// bounds would carry a negative length. The forward loop is the control.
    #[test]
    fn test_c_style_reversed_bounds_are_not_rewritten() {
        let forward = for_loop(
            init_at(1, int_lit(0)),
            cond_lt(1, 3),
            update_inc(1),
            store_i8(1, e(HirExprKind::IntLiteral(0), HirType::I8)),
        );
        assert!(
            try_rewrite_for_loop(
                &forward,
                &BodyFacts::of(&no_aliases(), &counts(&[(0, 8)]), &HashSet::new())
            )
            .is_some(),
            "`0..3` is a memset"
        );
        let reversed = for_loop(
            init_at(1, int_lit(5)),
            cond_lt(1, 3),
            update_inc(1),
            store_i8(1, e(HirExprKind::IntLiteral(0), HirType::I8)),
        );
        assert!(
            try_rewrite_for_loop(
                &reversed,
                &BodyFacts::of(&no_aliases(), &counts(&[(0, 8)]), &HashSet::new())
            )
            .is_none(),
            "a reversed range must not become a memset"
        );
    }

    /// A loop from `1` fills `[1, 8)`: the lower bound lands in the `ArrayFill`
    /// range as the literal it was written as.
    #[test]
    fn test_c_style_fill_starting_at_one_keeps_the_literal_lower_bound() {
        let from_one = for_loop(
            init_at(1, int_lit(1)),
            cond_lt(1, 8),
            update_inc(1),
            store_i8(1, e(HirExprKind::IntLiteral(0), HirType::I8)),
        );
        let mut rewritten = try_rewrite_for_loop(
            &from_one,
            &BodyFacts::of(&no_aliases(), &counts(&[(0, 8)]), &HashSet::new()),
        )
        .expect("a fill from one over eight slots must rewrite");
        let HirStmtKind::ArrayFill(fill) = rewritten.remove(0).kind else {
            panic!("expected ArrayFill");
        };
        assert!(
            matches!(fill.range.lo.kind, HirExprKind::IntLiteral(1)),
            "the range keeps `1` as its lower bound"
        );
    }

    /// `for (i = -1; i < 8; i++)` writes slot `-1`; a negative start is refused,
    /// and the start at `1` is the control.
    #[test]
    fn test_c_style_fill_with_a_negative_start_is_not_rewritten() {
        let from_one = for_loop(
            init_at(1, int_lit(1)),
            cond_lt(1, 8),
            update_inc(1),
            store_i8(1, e(HirExprKind::IntLiteral(0), HirType::I8)),
        );
        assert!(
            try_rewrite_for_loop(
                &from_one,
                &BodyFacts::of(&no_aliases(), &counts(&[(0, 8)]), &HashSet::new())
            )
            .is_some(),
            "a start at one is a memset"
        );
        let negative = for_loop(
            init_at(1, int_lit(-1)),
            cond_lt(1, 8),
            update_inc(1),
            store_i8(1, e(HirExprKind::IntLiteral(0), HirType::I8)),
        );
        assert!(
            try_rewrite_for_loop(
                &negative,
                &BodyFacts::of(&no_aliases(), &counts(&[(0, 8)]), &HashSet::new())
            )
            .is_none(),
            "a negative start writes below the buffer base"
        );
    }

    /// `a[i] = 7` over `i32` slots tiles no single byte, so memset cannot carry
    /// it; `a[i] = -1` tiles `0xFF` and is the control.
    #[test]
    fn test_c_style_wide_fill_with_a_non_tiling_constant_is_not_rewritten() {
        let not_a_byte_pattern = for_loop(
            init_let(1),
            cond_lt(1, 8),
            update_inc(1),
            store_of(HirType::I32, 1, e(HirExprKind::IntLiteral(7), HirType::I32)),
        );
        assert!(
            try_rewrite_for_loop(
                &not_a_byte_pattern,
                &BodyFacts::of(&no_aliases(), &counts(&[(0, 8)]), &HashSet::new())
            )
            .is_none(),
            "0x00000007 is not one byte repeated"
        );
        let all_ones = for_loop(
            init_let(1),
            cond_lt(1, 8),
            update_inc(1),
            store_of(
                HirType::I32,
                1,
                e(HirExprKind::IntLiteral(-1), HirType::I32),
            ),
        );
        let mut rewritten = try_rewrite_for_loop(
            &all_ones,
            &BodyFacts::of(&no_aliases(), &counts(&[(0, 8)]), &HashSet::new()),
        )
        .expect("all-ones i32 tiles one byte and must rewrite");
        let HirStmtKind::ArrayFill(fill) = rewritten.remove(0).kind else {
            panic!("expected ArrayFill");
        };
        assert!(
            matches!(fill.fill_byte, FillByte::Const(0xFF)),
            "the tiled byte is 0xFF"
        );
    }

    /// A runtime fill byte is admitted only for a one-byte element: an `i32`
    /// store of a loop-invariant local needs four bytes per slot and stays. The
    /// `i8` store of the same local is the control.
    #[test]
    fn test_c_style_wide_runtime_fill_is_not_rewritten() {
        let wide = for_loop(
            init_let(1),
            cond_lt(1, 8),
            update_inc(1),
            store_of(HirType::I32, 1, local(2, HirType::I32)),
        );
        assert!(
            try_rewrite_for_loop(
                &wide,
                &BodyFacts::of(&no_aliases(), &counts(&[(0, 8)]), &HashSet::new())
            )
            .is_none(),
            "a runtime byte cannot fill a four-byte element with one memset"
        );
        let narrow = for_loop(
            init_let(1),
            cond_lt(1, 8),
            update_inc(1),
            store_of(HirType::I8, 1, local(2, HirType::I8)),
        );
        assert!(
            try_rewrite_for_loop(
                &narrow,
                &BodyFacts::of(&no_aliases(), &counts(&[(0, 8)]), &HashSet::new())
            )
            .is_some(),
            "the one-byte element takes the runtime memset"
        );
    }

    /// `a[i] = i` varies with the index, so no single byte fills the range; the
    /// loop-invariant `a[i] = v` is the control.
    #[test]
    fn test_c_style_fill_value_reading_the_induction_is_not_rewritten() {
        let varies = for_loop(
            init_let(1),
            cond_lt(1, 8),
            update_inc(1),
            store_of(HirType::I8, 1, local(1, HirType::I8)),
        );
        assert!(
            try_rewrite_for_loop(
                &varies,
                &BodyFacts::of(&no_aliases(), &counts(&[(0, 8)]), &HashSet::new())
            )
            .is_none(),
            "a value that reads the induction changes every iteration"
        );
        let invariant = for_loop(
            init_let(1),
            cond_lt(1, 8),
            update_inc(1),
            store_of(HirType::I8, 1, local(2, HirType::I8)),
        );
        assert!(
            try_rewrite_for_loop(
                &invariant,
                &BodyFacts::of(&no_aliases(), &counts(&[(0, 8)]), &HashSet::new())
            )
            .is_some(),
            "a loop-invariant value is the control"
        );
    }

    /// `a[i] = f()` evaluates a call once per slot; a memset would evaluate it
    /// once. The loop-invariant local is the control.
    #[test]
    fn test_c_style_fill_value_that_calls_is_not_rewritten() {
        let call_value = e(
            HirExprKind::Call(axle_hir::expr::HirCallExpr {
                target: axle_hir::expr::HirCallTarget::Function(
                    axle_hir_core::ids::FunctionId::new(0),
                ),
                args: Vec::new(),
                callee_span: sp(),
                effect: Default::default(),
            }),
            HirType::I8,
        );
        let calls = for_loop(
            init_let(1),
            cond_lt(1, 8),
            update_inc(1),
            store_of(HirType::I8, 1, call_value),
        );
        assert!(
            try_rewrite_for_loop(
                &calls,
                &BodyFacts::of(&no_aliases(), &counts(&[(0, 8)]), &HashSet::new())
            )
            .is_none(),
            "a call per slot must not become one memset"
        );
        let invariant = for_loop(
            init_let(1),
            cond_lt(1, 8),
            update_inc(1),
            store_of(HirType::I8, 1, local(2, HirType::I8)),
        );
        assert!(
            try_rewrite_for_loop(
                &invariant,
                &BodyFacts::of(&no_aliases(), &counts(&[(0, 8)]), &HashSet::new())
            )
            .is_some(),
            "a loop-invariant value is the control"
        );
    }

    /// A copy between buffers the alias map cannot prove distinct could overlap,
    /// and `memcpy` is undefined on overlap; the fresh-buffer twin is the control.
    #[test]
    fn test_c_style_copy_between_unproven_buffers_is_not_rewritten() {
        let copy = for_loop(
            init_let(1),
            cond_lt(1, 8),
            update_inc(1),
            copy_i8_with(0, local(1, HirType::I64), 3, local(1, HirType::I64)),
        );
        let fresh = fresh_i8_buffers(&[0, 3]);
        let mut rewritten = try_rewrite_for_loop(
            &copy,
            &BodyFacts::of(&fresh, &counts(&[(0, 8), (3, 8)]), &HashSet::new()),
        )
        .expect("distinct buffers must copy");
        assert!(matches!(
            rewritten.remove(0).kind,
            HirStmtKind::ArrayCopy(_)
        ));
        assert!(
            try_rewrite_for_loop(
                &copy,
                &BodyFacts::of(&no_aliases(), &counts(&[(0, 8), (3, 8)]), &HashSet::new())
            )
            .is_none(),
            "buffers with no distinctness proof stay a loop"
        );
    }

    /// `dst[i + 1] = src[i]` is a shifted store, not a copy onto the induction's
    /// own slot. The same copy at `dst[i]` between distinct buffers is the control.
    #[test]
    fn test_c_style_store_one_slot_ahead_of_the_induction_is_not_a_bulk_copy() {
        let fresh = fresh_i8_buffers(&[0, 3]);
        let ahead = for_loop(
            init_let(1),
            cond_lt(1, 8),
            update_inc(1),
            copy_i8_with(0, successor_of(1), 3, local(1, HirType::I64)),
        );
        assert!(
            try_rewrite_for_loop(
                &ahead,
                &BodyFacts::of(&fresh, &counts(&[(0, 8), (3, 8)]), &HashSet::new())
            )
            .is_none(),
            "a store at `i + 1` is not the induction's slot"
        );
        let aligned = for_loop(
            init_let(1),
            cond_lt(1, 8),
            update_inc(1),
            copy_i8_with(0, local(1, HirType::I64), 3, local(1, HirType::I64)),
        );
        assert!(
            try_rewrite_for_loop(
                &aligned,
                &BodyFacts::of(&fresh, &counts(&[(0, 8), (3, 8)]), &HashSet::new())
            )
            .is_some(),
            "the aligned copy between distinct buffers is the control"
        );
    }
}
