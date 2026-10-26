//! Pattern detection for the uninit-alloc fill-loop rewrite.
//!
//! Splits out the read-only matchers that decide whether a
//! `let arr = T[N];` + `for (idx of 0..N) arr[idx] = …;` pair is the
//! exhaustive-fill shape the rewrite can target. None of these
//! functions mutate the HIR.

use std::collections::HashSet;

use axle_hir::{
    HirAssignExpr, HirExpr, HirExprKind, HirForPattern, HirLValue, HirStmt, HirStmtKind, LocalId,
};

use axle_hir_facts::loops::counted;
use axle_hir_facts::place::addr_taken::AddressTaken;

use super::local_uses::{
    block_can_divert, expr_mutates_local, expr_references_local, stmt_can_divert,
    stmt_references_local, stmts_mutate_local,
};
use crate::hir_analyses::alloc_routing::array_repeat_freed_when_uninit;

/// A freshly declared `T[N](0)` buffer: the local and its literal count `N`,
/// which the fill loop's range is matched against.
#[derive(Clone, Copy)]
pub(super) struct ZeroFilledArray {
    pub(super) local: LocalId,
    pub(super) count: i128,
}

/// Match `let local : T = T[N](0)` (zero-byte fill, literal count).
pub(super) fn decl_array_zero_count(stmt: &HirStmt) -> Option<ZeroFilledArray> {
    let HirStmtKind::VariableDecl(decl) = &stmt.kind else {
        return None;
    };
    let init = decl.init.as_ref()?;
    let HirExprKind::ArrayRepeat {
        value,
        count,
        uninit_ok,
        strategy: _,
        fill_byte: _,
        headered: _,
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
    // Only flip a buffer that, once the fill is dropped, still routes to a heap
    // tier `drop_insertion` frees: a stack-alloca buffer registered no scope-exit
    // free, so flipping it would `malloc` a buffer nobody frees. Keeping its
    // zero-fill is always sound — an exhaustive write covers the alloca before
    // any read.
    if !array_repeat_freed_when_uninit(value, count) {
        return None;
    }
    Some(ZeroFilledArray {
        local: decl.local,
        count: n,
    })
}

/// `true` when `stmt` is `for (idx of 0..count) { … }` whose body
/// covers every index of `local` exactly once and never reads
/// `local`.
pub(super) fn for_loop_writes_all(stmt: &HirStmt, array: ZeroFilledArray) -> bool {
    let ZeroFilledArray { local, count } = array;
    let HirStmtKind::ForOf(for_of) = &stmt.kind else {
        return false;
    };
    let HirForPattern::Identifier(idx_local) = for_of.pattern else {
        return false;
    };
    let HirExprKind::RangeBinary(range) = &for_of.iterable.kind else {
        return false;
    };
    // `0..N` and `0..=N-1` cover the same N elements; the upper bound the
    // range must carry differs by one between the two spellings.
    let Some(expected_hi) = (if range.inclusive {
        count.checked_sub(1)
    } else {
        Some(count)
    }) else {
        return false;
    };
    if !int_literal_eq(&range.lo, 0) || !int_literal_eq(&range.hi, expected_hi) {
        return false;
    }
    let body = &for_of.body;
    // The exhaustive-fill proof needs the canonical store to run on EVERY
    // iteration and to write a distinct index each time. Two body shapes break
    // that and leave elements observing raw heap bytes:
    //
    //  * a `break` / `continue` / `return` / `throw` skips the store some
    //    iterations;
    //  * mutating the induction (`idx = …`, `idx += …`, `idx++`, `&idx`) stops
    //    the `0..N` range proving "each index once".
    //
    // Reject either — keeping the zero-fill is always sound.
    if block_can_divert(body) {
        return false;
    }
    if stmts_mutate_local(&body.stmts, idx_local) {
        return false;
    }
    if !stores_each_index_once(&body.stmts, local, idx_local) {
        return false;
    }
    if let Some(tail) = &body.result {
        if expr_references_local(tail, local) {
            return false;
        }
        // The induction-mutation guard above scans only `body.stmts`; a tail
        // `result` (a block's last expression with no trailing `;`) sits outside
        // it, so an `idx = …` / `idx++` parked there would slip past and break
        // the "each index visited once" proof, leaving skipped elements as raw
        // heap bytes.
        if expr_mutates_local(tail, idx_local) {
            return false;
        }
    }
    true
}

/// `true` when `stmts` hold exactly one top-level `local[idx] = rhs` — over a
/// read-only `rhs` that never reads `local` — and no other statement touches
/// `local`.
///
/// The body half of the exhaustive-fill proof, shared by every loop form; the
/// callers prove the range.
fn stores_each_index_once(stmts: &[HirStmt], local: LocalId, idx_local: LocalId) -> bool {
    let mut total_writes = 0usize;
    for s in stmts {
        match top_level_indexed_store(s, local, idx_local) {
            StoreShape::Match { rhs } => {
                total_writes += 1;
                if expr_references_local(rhs, local) {
                    return false;
                }
                // A store RHS that can call leaves the buffer tail (`k..N`) as
                // raw heap bytes if it diverts mid-fill, which `block_can_divert`
                // cannot see (it reads statements, not a call's exception). Require
                // the RHS read-only — conservative, at worst a retained zero-fill.
                if !rhs.is_read_only_expr() {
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
    total_writes == 1
}

/// `true` when `stmt` is `while (i < count) { …; i = i + 1 }` whose body stores
/// `local[i]` exactly once and never reads `local`, with `i` known to be `0` when
/// the loop starts (`zeroed`).
///
/// The `while` spelling of [`for_loop_writes_all`]: the bound is the literal
/// `count`, the induction is written only by its own unit step
/// ([`counted::of_while`]) and was zero on entry, so the body runs once per
/// index of `0..count`.
pub(super) fn while_loop_writes_all(
    stmt: &HirStmt,
    array: ZeroFilledArray,
    zeroed: &HashSet<LocalId>,
    addr_taken: &AddressTaken,
) -> bool {
    let ZeroFilledArray { local, count } = array;
    let HirStmtKind::While(w) = &stmt.kind else {
        return false;
    };
    let Some(shape) = counted::of_while(w, addr_taken) else {
        return false;
    };
    if shape.step != 1 || !int_literal_eq(shape.limit, count) || !zeroed.contains(&shape.induction)
    {
        return false;
    }
    // The same split `of_while` just took the step out of — read from it rather
    // than re-derived, so this body half and the header half cannot come from
    // two readings of one loop.
    let Some((_, before_step)) = counted::trailing_step(&w.body) else {
        return false;
    };
    // A body that can leave early is the one way an iteration skips its store.
    if before_step.iter().any(stmt_can_divert) {
        return false;
    }
    stores_each_index_once(before_step, local, shape.induction)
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

fn int_literal_eq(expr: &HirExpr, value: i128) -> bool {
    expr.as_int_literal() == Some(value)
}
