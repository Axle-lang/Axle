//! Pattern detection for the uninit-alloc fill-loop rewrite.
//!
//! Splits out the read-only matchers that decide whether a
//! `let arr = T[N];` + `for (idx of 0..N) arr[idx] = …;` pair is the
//! exhaustive-fill shape the rewrite can target. None of these
//! functions mutate the HIR.

use axle_hir::{
    HirAssignExpr, HirExpr, HirExprKind, HirForPattern, HirLValue, HirStmt, HirStmtKind, LocalId,
};

use super::local_uses::{
    block_can_divert, expr_references_local, stmt_references_local, stmts_mutate_local,
};

/// Match `let local : T = T[N](0)` (zero-byte fill, literal count).
/// Returns the local id and `N` so the caller can match it against
/// the upcoming for-loop's range.
pub(super) fn decl_array_zero_count(stmt: &HirStmt) -> Option<(LocalId, i64)> {
    let HirStmtKind::VariableDecl(decl) = &stmt.kind else {
        return None;
    };
    let init = decl.init.as_ref()?;
    let HirExprKind::ArrayRepeat {
        value,
        count,
        uninit_ok,
        strategy: _,
    } = &init.kind
    else {
        return None;
    };
    if *uninit_ok {
        // Already flipped on a previous run — idempotent.
        return None;
    }
    if !is_zero_byte_literal(value) {
        return None;
    }
    let HirExprKind::IntLiteral(n) = count.kind else {
        return None;
    };
    if n < 0 {
        return None;
    }
    Some((decl.local, n))
}

/// `true` when `stmt` is `for (idx of 0..count) { … }` whose body
/// covers every index of `local` exactly once and never reads
/// `local`.
pub(super) fn for_loop_writes_all(stmt: &HirStmt, local: LocalId, count: i64) -> bool {
    let HirStmtKind::ForOf(for_of) = &stmt.kind else {
        return false;
    };
    let HirForPattern::Identifier(idx_local) = for_of.pattern else {
        return false;
    };
    let HirExprKind::RangeBinary(range) = &for_of.iterable.kind else {
        return false;
    };
    // Inclusive ranges (`0..=N-1`) cover the same N elements as the
    // exclusive `0..N` shape, but we only accept the exclusive form
    // here because the fill loops in the wild all use `0..count`.
    if range.inclusive {
        return false;
    }
    if !int_literal_eq(&range.lo, 0) || !int_literal_eq(&range.hi, count) {
        return false;
    }
    let body = &for_of.body;
    // The exhaustive-fill proof requires that the canonical store runs
    // on EVERY iteration and that each iteration writes a distinct
    // index. Two body shapes break that and would leave some element
    // observing raw heap bytes (uninitialised-memory read / info leak):
    //
    //  * a `break` / `continue` / `return` / `throw` can skip the store
    //    on some iterations;
    //  * mutating the induction index (`idx = …`, `idx += …`, `idx++`,
    //    `&idx`) makes the `0..N` range stop proving "each index once".
    //
    // Reject either — keeping the zero-fill is always sound, so when in
    // doubt we retain it.
    if block_can_divert(body) {
        return false;
    }
    if stmts_mutate_local(&body.stmts, idx_local) {
        return false;
    }
    let mut total_writes = 0usize;
    for s in &body.stmts {
        match top_level_indexed_store(s, local, idx_local) {
            StoreShape::Match { rhs } => {
                total_writes += 1;
                if expr_references_local(rhs, local) {
                    return false;
                }
            }
            StoreShape::OtherStmt(s) => {
                if stmt_references_local(s, local) {
                    return false;
                }
            }
            StoreShape::Disqualifying => return false,
        }
    }
    if let Some(tail) = &body.result {
        if expr_references_local(tail, local) {
            return false;
        }
    }
    total_writes == 1
}

/// Classify a body statement against the `local[idx] = …` pattern.
/// Anything that references `local` outside of that exact shape is
/// reported back to the caller for a recursive subtree-walk check.
pub(super) enum StoreShape<'a> {
    Match { rhs: &'a HirExpr },
    OtherStmt(&'a HirStmt),
    Disqualifying,
}

fn top_level_indexed_store(stmt: &HirStmt, local: LocalId, idx_local: LocalId) -> StoreShape<'_> {
    let HirStmtKind::Expression(e) = &stmt.kind else {
        return StoreShape::OtherStmt(stmt);
    };
    let HirExprKind::Assign(HirAssignExpr { target, value }) = &e.kind else {
        return StoreShape::OtherStmt(stmt);
    };
    let HirLValue::Index { receiver, idx, .. } = target else {
        return StoreShape::OtherStmt(stmt);
    };
    let HirExprKind::Local(recv_local) = receiver.kind else {
        return StoreShape::OtherStmt(stmt);
    };
    if recv_local != local {
        return StoreShape::OtherStmt(stmt);
    }
    let HirExprKind::Local(used_idx) = idx.kind else {
        return StoreShape::Disqualifying;
    };
    if used_idx != idx_local {
        return StoreShape::Disqualifying;
    }
    StoreShape::Match { rhs: value }
}

fn is_zero_byte_literal(expr: &HirExpr) -> bool {
    match &expr.kind {
        HirExprKind::IntLiteral(0) => true,
        HirExprKind::BoolLiteral(false) => true,
        HirExprKind::FloatLiteral(f) => *f == 0.0 && !f.is_sign_negative(),
        HirExprKind::CharLiteral(c) => *c == '\0',
        _ => false,
    }
}

fn int_literal_eq(expr: &HirExpr, value: i64) -> bool {
    expr.as_int_literal() == Some(value)
}
