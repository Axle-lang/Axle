//! Drop the zero-fill from `let arr = T[N];` when sema can prove the
//! buffer is overwritten in full by an immediately-following loop —
//! the canonical
//!
//! ```text
//! let bigArr : i32[N] = i32[N];
//! for (idx of 0..N) { bigArr[idx] = …; }
//! ```
//!
//! shape that shows up at the head of every benchmark / numerical
//! kernel. Without this pass, codegen emits `calloc(N, sizeof(T))`
//! and the libc `memset(0)` traversal wastes 40 Mo of bandwidth on a
//! `i32[10_000_000]` whose every element is overwritten three lines
//! later. Setting `uninit_ok = true` on the [`HirExprKind::ArrayRepeat`]
//! lets `aggregates::array::array_repeat` short-circuit to plain
//! `malloc` — no zero-fill, no memset.
//!
//! ## What we accept
//!
//! For each `VariableDecl(local, ArrayRepeat { value: 0, count: N })`
//! followed immediately by a `ForOf` over an exclusive literal range
//! whose endpoints match `0..N`, the body must:
//!
//! * Contain a top-level `local[idx] = <expr>` assignment whose
//!   index is the loop's pattern binding.
//! * Not reference `local` anywhere else (no read, no `&local`,
//!   no nested `local[idx]`, no other write).
//! * Not nest the canonical store inside an `if` / `while` / `for` —
//!   a conditional store would leave some elements observing the
//!   pre-init bit pattern.
//!
//! Anything outside that narrow shape falls through. This is a
//! correctness pass first, perf pass second: a single false positive
//! exposes uninitialised memory to user code.

use axle_hir::visitor::{walk_hir_block_mut, HirVisit, HirVisitMut};
use axle_hir::{
    HirAssignExpr, HirBlock, HirExpr, HirExprKind, HirForPattern, HirLValue, HirProgram, HirStmt,
    HirStmtKind, LocalId,
};

/// Public entry: scan every function body and flip `uninit_ok` on
/// every `ArrayRepeat` that matches the fill-loop pattern.
pub fn run(program: &mut HirProgram) {
    let mut p = UninitAllocPass;
    p.visit_program(program);
}

struct UninitAllocPass;

impl HirVisitMut for UninitAllocPass {
    fn visit_block(&mut self, block: &mut HirBlock) {
        // Recurse first so nested blocks (`if`/`for`/`while` bodies)
        // get their own pattern scans before we inspect the parent
        // statement list. The pattern is intentionally local: we only
        // look at consecutive `decl ; for` pairs at the same nesting
        // level.
        walk_hir_block_mut(self, block);
        scan_block(block);
    }
}

/// Walk `block.stmts` looking for `decl ; for` pairs and rewrite the
/// matching `ArrayRepeat` in place when the fill loop is exhaustive.
fn scan_block(block: &mut HirBlock) {
    let n = block.stmts.len();
    if n < 2 {
        return;
    }
    // Collect indices to mutate, then mutate in a second pass — we
    // can't borrow the slice mutably while still peeking at `[i+1]`.
    let mut to_mark: Vec<usize> = Vec::new();
    for i in 0..n - 1 {
        let Some((local, count)) = decl_array_zero_count(&block.stmts[i]) else {
            continue;
        };
        if for_loop_writes_all(&block.stmts[i + 1], local, count) {
            to_mark.push(i);
        }
    }
    for i in to_mark {
        flip_uninit_ok(&mut block.stmts[i]);
    }
}

/// Match `let local : T = T[N](0)` (zero-byte fill, literal count).
/// Returns the local id and `N` so the caller can match it against
/// the upcoming for-loop's range.
fn decl_array_zero_count(stmt: &HirStmt) -> Option<(LocalId, i64)> {
    let HirStmtKind::VariableDecl(decl) = &stmt.kind else {
        return None;
    };
    let init = decl.init.as_ref()?;
    let HirExprKind::ArrayRepeat {
        value,
        count,
        uninit_ok,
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
fn for_loop_writes_all(stmt: &HirStmt, local: LocalId, count: i64) -> bool {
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
enum StoreShape<'a> {
    Match { rhs: &'a HirExpr },
    OtherStmt(&'a HirStmt),
    Disqualifying,
}

fn top_level_indexed_store<'a>(
    stmt: &'a HirStmt,
    local: LocalId,
    idx_local: LocalId,
) -> StoreShape<'a> {
    let HirStmtKind::Expression(e) = &stmt.kind else {
        return StoreShape::OtherStmt(stmt);
    };
    let HirExprKind::Assign(HirAssignExpr { target, value }) = &e.kind else {
        return StoreShape::OtherStmt(stmt);
    };
    let HirLValue::Index { receiver, idx } = target else {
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

fn flip_uninit_ok(stmt: &mut HirStmt) {
    let HirStmtKind::VariableDecl(decl) = &mut stmt.kind else {
        return;
    };
    let Some(init) = decl.init.as_mut() else {
        return;
    };
    if let HirExprKind::ArrayRepeat { uninit_ok, .. } = &mut init.kind {
        *uninit_ok = true;
    }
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
    matches!(&expr.kind, HirExprKind::IntLiteral(v) if *v == value)
}

/// Searches a sub-tree for any reference to `target`. Built on the
/// `HirVisit` infrastructure so every variant of HIR is covered
/// without duplicating walker logic in this module.
struct LocalUseFinder {
    target: LocalId,
    found: bool,
}

impl HirVisit for LocalUseFinder {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if self.found {
            return;
        }
        if let HirExprKind::Local(id) = &expr.kind {
            if *id == self.target {
                self.found = true;
                return;
            }
        }
        axle_hir::visitor::walk_hir_expr(self, expr);
    }

    fn visit_lvalue(&mut self, lvalue: &HirLValue) {
        if self.found {
            return;
        }
        if let HirLValue::Local(id) = lvalue {
            if *id == self.target {
                self.found = true;
                return;
            }
        }
        axle_hir::visitor::walk_hir_lvalue(self, lvalue);
    }
}

fn expr_references_local(expr: &HirExpr, local: LocalId) -> bool {
    let mut f = LocalUseFinder {
        target: local,
        found: false,
    };
    f.visit_expr(expr);
    f.found
}

fn stmt_references_local(stmt: &HirStmt, local: LocalId) -> bool {
    let mut f = LocalUseFinder {
        target: local,
        found: false,
    };
    f.visit_stmt(stmt);
    f.found
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_common::Mutability;
    use axle_diagnostics::Span;
    use axle_hir::{
        ArithOp, HirArithBinary, HirAssignExpr, HirBlock, HirExpr, HirExprKind, HirForOfStmt,
        HirForPattern, HirIndexExpr, HirLValue, HirNodeId, HirRangeBinary, HirStmt, HirStmtKind,
        HirType, HirVariableDecl, LocalId,
    };

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn lit_int(v: i64) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::IntLiteral(v),
        )
    }

    fn local_expr(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::Local(LocalId::new(id)),
        )
    }

    fn array_repeat_zero(count: i64) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::HeapOwned(Box::new(HirType::I32)),
            HirExprKind::ArrayRepeat {
                value: Box::new(lit_int(0)),
                count: Box::new(lit_int(count)),
                uninit_ok: false,
            },
        )
    }

    fn decl(local_id: u32, init: HirExpr) -> HirStmt {
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(local_id),
                name: format!("v{}", local_id),
                ty: HirType::HeapOwned(Box::new(HirType::I32)),
                init: Some(init),
                mutability: Mutability::Mutable,
            }),
            sp(),
        )
    }

    fn store_arr_idx(arr: u32, idx: u32, value: HirExpr) -> HirStmt {
        HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(
                HirNodeId::new(0),
                sp(),
                HirType::Unit,
                HirExprKind::Assign(HirAssignExpr {
                    target: HirLValue::Index {
                        receiver: Box::new(local_expr(arr)),
                        idx: Box::new(local_expr(idx)),
                    },
                    value: Box::new(value),
                }),
            )),
            sp(),
        )
    }

    fn for_of_zero_to_n(idx_local: u32, count: i64, body: HirBlock) -> HirStmt {
        let range = HirRangeBinary {
            inclusive: false,
            lo: Box::new(lit_int(0)),
            hi: Box::new(lit_int(count)),
        };
        let iterable = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::RangeBinary(range),
        );
        HirStmt::new(
            HirStmtKind::ForOf(HirForOfStmt {
                pattern: HirForPattern::Identifier(LocalId::new(idx_local)),
                iterable,
                body,
                vectorize_hint: None,
                has_outer_continue: false,
            }),
            sp(),
        )
    }

    fn extract_uninit_ok(stmt: &HirStmt) -> Option<bool> {
        let HirStmtKind::VariableDecl(d) = &stmt.kind else {
            return None;
        };
        let HirExprKind::ArrayRepeat { uninit_ok, .. } = &d.init.as_ref()?.kind else {
            return None;
        };
        Some(*uninit_ok)
    }

    /// `let arr = i32[N]; for (idx of 0..N) arr[idx] = 0;` — every
    /// element written, no read of `arr`. Pass should flip the flag.
    #[test]
    fn fully_overwriting_loop_flips_flag() {
        let body = HirBlock::new(vec![store_arr_idx(0, 1, lit_int(7))], sp());
        let mut block = HirBlock::new(
            vec![
                decl(0, array_repeat_zero(10)),
                for_of_zero_to_n(1, 10, body),
            ],
            sp(),
        );
        scan_block(&mut block);
        assert_eq!(extract_uninit_ok(&block.stmts[0]), Some(true));
    }

    /// Range mismatch (`0..N+1` instead of `0..N`) — partial cover,
    /// can't drop the zero-init.
    #[test]
    fn range_mismatch_keeps_calloc() {
        let body = HirBlock::new(vec![store_arr_idx(0, 1, lit_int(7))], sp());
        let mut block = HirBlock::new(
            vec![
                decl(0, array_repeat_zero(10)),
                for_of_zero_to_n(1, 11, body),
            ],
            sp(),
        );
        scan_block(&mut block);
        assert_eq!(extract_uninit_ok(&block.stmts[0]), Some(false));
    }

    /// `arr` read on the rhs of its own store — observes the
    /// pre-init bit pattern, must keep the calloc.
    #[test]
    fn self_read_in_rhs_keeps_calloc() {
        let body = HirBlock::new(
            vec![store_arr_idx(
                0,
                1,
                HirExpr::new(
                    HirNodeId::new(0),
                    sp(),
                    HirType::I32,
                    HirExprKind::Index(HirIndexExpr {
                        receiver: Box::new(local_expr(0)),
                        idx: Box::new(local_expr(1)),
                    }),
                ),
            )],
            sp(),
        );
        let mut block = HirBlock::new(
            vec![
                decl(0, array_repeat_zero(10)),
                for_of_zero_to_n(1, 10, body),
            ],
            sp(),
        );
        scan_block(&mut block);
        assert_eq!(extract_uninit_ok(&block.stmts[0]), Some(false));
    }

    /// Body has additional non-touching statements — still safe.
    #[test]
    fn extra_unrelated_stmts_still_match() {
        let other_assign = HirStmt::new(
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
                        HirExprKind::ArithBinary(HirArithBinary {
                            op: ArithOp::Add,
                            lhs: Box::new(local_expr(2)),
                            rhs: Box::new(lit_int(1)),
                        }),
                    )),
                }),
            )),
            sp(),
        );
        let body = HirBlock::new(vec![other_assign, store_arr_idx(0, 1, lit_int(7))], sp());
        let mut block = HirBlock::new(
            vec![
                decl(0, array_repeat_zero(10)),
                for_of_zero_to_n(1, 10, body),
            ],
            sp(),
        );
        scan_block(&mut block);
        assert_eq!(extract_uninit_ok(&block.stmts[0]), Some(true));
    }

    /// Two writes in the same iteration — not a clean exhaustive
    /// fill; reject conservatively.
    #[test]
    fn double_write_keeps_calloc() {
        let body = HirBlock::new(
            vec![
                store_arr_idx(0, 1, lit_int(7)),
                store_arr_idx(0, 1, lit_int(8)),
            ],
            sp(),
        );
        let mut block = HirBlock::new(
            vec![
                decl(0, array_repeat_zero(10)),
                for_of_zero_to_n(1, 10, body),
            ],
            sp(),
        );
        scan_block(&mut block);
        assert_eq!(extract_uninit_ok(&block.stmts[0]), Some(false));
    }
}
