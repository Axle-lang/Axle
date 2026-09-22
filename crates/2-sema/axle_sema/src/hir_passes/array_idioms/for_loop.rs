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
//!     `i = i + 1`).
//!
//! The bounds `lo` / `hi` must be hoistable — neither may read the
//! induction variable, so the derived range is loop-invariant exactly
//! like a `for-of` range. Any descending compare, non-unit step, missing
//! clause, or induction-dependent bound leaves the `ForLoop` untouched.
//!
//! A body of exactly one matching statement rewrites directly; a body
//! carrying other, independent statements alongside it goes through
//! [`super::fission::try_peel`] instead, exactly as the `for-of` path
//! does — see the module-level fission section in `super`.

use std::collections::HashMap;

use axle_hir::{
    ArithOp, CmpOp, CompoundOp, HirExpr, HirExprKind, HirLValue, HirRangeBinary, HirStmt,
    HirStmtKind, HirVariableDecl, IncDecOp, LocalId, RangeSignedness,
};

use super::alias::AliasMap;
use super::{fission, recognise};

/// Rewrite a counted C-style `for` whose body matches the fill / copy
/// idiom into an `ArrayFill` / `ArrayCopy` (a single-statement body) or
/// a peeled bulk op plus a residual `for` (a fissionable multi-statement
/// body). `None` when the header is not the ascending unit-step shape,
/// or the body matches neither directly nor via fission. Delegates the
/// body recognition to [`super::recognise::recognise_fill_or_copy`] /
/// [`super::fission::try_peel`].
pub(super) fn try_rewrite_for_loop(
    stmt: &HirStmt,
    aliases: &AliasMap,
    buf_counts: &HashMap<LocalId, u64>,
) -> Option<Vec<HirStmt>> {
    let HirStmtKind::ForLoop(for_loop) = &stmt.kind else {
        return None;
    };
    let (induction, lo) = init_induction_lo(for_loop.init.as_deref()?)?;
    let (hi, inclusive) = condition_hi(for_loop.condition.as_ref()?, induction)?;
    if !update_is_unit_ascending(for_loop.update.as_ref()?, induction) {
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
    if let Some(one) = recognise::recognise_fill_or_copy(
        induction,
        &range,
        &for_loop.body,
        stmt.span,
        aliases,
        buf_counts,
    ) {
        return Some(vec![one]);
    }
    let (bulk, residual) =
        fission::try_peel(induction, &range, &for_loop.body, aliases, buf_counts)?;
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
    if !is_local(&c.lhs, induction) {
        return None;
    }
    match c.op {
        CmpOp::Less => Some((c.rhs.as_ref(), false)),
        CmpOp::LessEq => Some((c.rhs.as_ref(), true)),
        CmpOp::Greater | CmpOp::GreaterEq | CmpOp::Eq | CmpOp::NotEq => None,
    }
}

/// `true` when `update` steps the induction up by exactly one:
/// `i++` / `++i`, `i += 1`, or `i = i + 1` (either operand order).
fn update_is_unit_ascending(update: &HirExpr, induction: LocalId) -> bool {
    match &update.kind {
        HirExprKind::IncDec(d) => {
            matches!(d.op, IncDecOp::PreInc | IncDecOp::PostInc)
                && lvalue_is_local(&d.target, induction)
        }
        HirExprKind::Compound(c) => {
            c.op == CompoundOp::Arith(ArithOp::Add)
                && lvalue_is_local(&c.target, induction)
                && is_int_one(&c.value)
        }
        HirExprKind::Assign(a) => {
            lvalue_is_local(&a.target, induction) && is_induction_plus_one(&a.value, induction)
        }
        _ => false,
    }
}

/// `i + 1` or `1 + i` where `i` is the induction variable.
fn is_induction_plus_one(expr: &HirExpr, induction: LocalId) -> bool {
    let HirExprKind::ArithBinary(b) = &expr.kind else {
        return false;
    };
    if b.op != ArithOp::Add {
        return false;
    }
    (is_local(&b.lhs, induction) && is_int_one(&b.rhs))
        || (is_local(&b.rhs, induction) && is_int_one(&b.lhs))
}

fn is_local(expr: &HirExpr, target: LocalId) -> bool {
    matches!(&expr.kind, HirExprKind::Local(id) if *id == target)
}

fn lvalue_is_local(lvalue: &HirLValue, target: LocalId) -> bool {
    lvalue.as_local() == Some(target)
}

fn is_int_one(expr: &HirExpr) -> bool {
    matches!(expr.as_int_literal(), Some(1))
}

#[cfg(test)]
mod tests {
    use axle_common::Mutability;
    use axle_diagnostics::Span;
    use axle_hir::{
        AccessBytes, BoundsCheckPolicy, FillByte, HirArithBinary, HirAssignExpr, HirBlock,
        HirCmpBinary, HirForLoopStmt, HirIncDecExpr, HirIndexExpr, HirLenSource, HirNodeId,
        HirType, IndexSignedness,
    };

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
                        check: BoundsCheckPolicy::default(),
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

    /// A `LocalId → element-count` proof map, shaped like the one
    /// `axle_hir_facts::place::counts::trusted_buf_counts` builds for the
    /// bindings a body never re-binds.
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
        let mut rewritten = try_rewrite_for_loop(&stmt, &no_aliases(), &counts(&[(0, 8)]))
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
        let mut rewritten = try_rewrite_for_loop(&stmt, &no_aliases(), &counts(&[(0, 8)]))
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
            try_rewrite_for_loop(&stmt, &no_aliases(), &counts(&[(0, 8)])).is_none(),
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
                    }),
                    HirType::I64,
                )),
            }),
            HirType::I64,
        );
        let body = store_i8(1, e(HirExprKind::IntLiteral(0), HirType::I8));
        let stmt = for_loop(init_let(1), cond_lt(1, 8), update, body);
        assert!(
            try_rewrite_for_loop(&stmt, &no_aliases(), &counts(&[(0, 8)])).is_none(),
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
            try_rewrite_for_loop(&stmt, &no_aliases(), &counts(&[(0, 8)])).is_none(),
            "a loop whose bound reads the induction var must not be rewritten"
        );
    }

    /// `for (i = 0; i < 8; i++) { dst[i] = src[i] }` between two distinct
    /// fresh buffers rewrites to an `ArrayCopy` — the copy body matcher is
    /// reached through the same normalised range.
    #[test]
    fn test_c_style_copy_between_distinct_buffers_rewrites() {
        use axle_hir::{HirAllocStrategy, HirVariableDecl as VDecl};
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
                            uninit_ok: false,
                            strategy: HirAllocStrategy::default(),
                            fill_byte: None,
                            headered: false,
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
                check: BoundsCheckPolicy::default(),
                len_source: HirLenSource::Unknown,
                bytes: AccessBytes::default(),
            }),
            HirType::I8,
        );
        let body = store_i8(1, src_load);
        let loop_stmt = for_loop(init_let(1), cond_lt(1, 8), update_inc(1), body);
        let block = HirBlock::new(vec![fresh(0), fresh(3), loop_stmt.clone()], sp());
        let aliases = AliasMap::build(&block);
        let mut rewritten = try_rewrite_for_loop(&loop_stmt, &aliases, &counts(&[(0, 8), (3, 8)]))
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
        let rewritten = try_rewrite_for_loop(&stmt, &no_aliases(), &counts(&[(0, 8)]))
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
}
