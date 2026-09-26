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
//! and the libc `memset(0)` traversal walks the whole buffer — the full
//! allocation's worth of write bandwidth — for an array whose every element
//! is overwritten three lines later. Setting `uninit_ok = true` on the [`HirExprKind::ArrayRepeat`]
//! lets `aggregates::array::array_repeat` short-circuit to plain
//! `malloc` — no zero-fill, no memset.
//!
//! ## What we accept
//!
//! For each `VariableDecl(local, ArrayRepeat { value: 0, count: N })`
//! followed by a `ForOf` over a literal range covering every index
//! (`0..N`, or the equivalent inclusive `0..=N-1`), the body must:
//!
//! * Contain a top-level `local[idx] = <expr>` assignment whose
//!   index is the loop's pattern binding.
//! * Not reference `local` anywhere else (no read, no `&local`,
//!   no nested `local[idx]`, no other write).
//! * Not nest the canonical store inside an `if` / `while` / `for` —
//!   a conditional store would leave some elements observing the
//!   pre-init bit pattern.
//!
//! The loop need not sit immediately after the declaration — the scan
//! walks forward across statements that provably neither reference the
//! buffer nor divert (`fill_loop_follows`), so the routine
//! `let buf = i32[N]; let total = 0; for …` shape is still recognised.
//!
//! Anything outside that narrow shape falls through. This is a
//! correctness pass first, perf pass second: a single false positive
//! exposes uninitialised memory to user code.

mod detect;
mod local_uses;

use axle_hir::visitor::{walk_hir_block_mut, HirVisitMut};
use axle_hir::{HirBlock, HirExprKind, HirProgram, HirStmt, HirStmtKind, LocalId};

use detect::{decl_array_zero_count, for_loop_writes_all};
use local_uses::{stmt_can_divert, stmt_references_local};

/// Public entry: scan every function body and flip `uninit_ok` on
/// every `ArrayRepeat` that matches the fill-loop pattern.
pub(super) fn run(program: &mut HirProgram) {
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

/// Walk `block.stmts` looking for a `decl … for` fill and rewrite the
/// matching `ArrayRepeat` in place when the fill loop is exhaustive.
fn scan_block(block: &mut HirBlock) {
    let n = block.stmts.len();
    if n < 2 {
        return;
    }
    // Collect indices to mutate, then mutate in a second pass — we
    // can't borrow the slice mutably while still scanning ahead.
    let mut to_mark: Vec<usize> = Vec::new();
    for i in 0..n - 1 {
        let Some((local, count)) = decl_array_zero_count(&block.stmts[i]) else {
            continue;
        };
        if fill_loop_follows(&block.stmts[i + 1..], local, count) {
            to_mark.push(i);
        }
    }
    for i in to_mark {
        flip_uninit_ok(&mut block.stmts[i]);
    }
}

/// `true` when the exhaustive fill loop for `local` appears in `rest`,
/// reachable across statements that provably leave the buffer alone.
///
/// `let buf = i32[N]; let total = 0; for (i of 0..N) { buf[i] = … }` is a
/// routine shape, and demanding the decl and the loop be adjacent lost it
/// to a single accumulator. Scanning forward is safe as long as nothing
/// in between can observe the buffer's raw bytes or skip the fill:
///
///   * a statement referencing `local` at all — a read, a write, an
///     `&local` — sees elements the fill has not reached;
///   * a statement that can `return` / `throw` — the fill never runs.
///
/// Either ends the search, keeping the (always-sound) zero-fill.
fn fill_loop_follows(rest: &[HirStmt], local: LocalId, count: i128) -> bool {
    for stmt in rest {
        if for_loop_writes_all(stmt, local, count) {
            return true;
        }
        if stmt_references_local(stmt, local) || stmt_can_divert(stmt) {
            return false;
        }
    }
    false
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

#[cfg(test)]
mod tests {
    use axle_common::Mutability;
    use axle_diagnostics::Span;
    use axle_hir::{
        AccessBytes, ArithOp, BoundsCheckPolicy, CallEffect, FunctionId, HirAllocStrategy,
        HirArithBinary, HirAssignExpr, HirBlock, HirCallTarget, HirExpr, HirExprKind, HirForOfStmt,
        HirForPattern, HirIfStmt, HirIncDecExpr, HirIndexExpr, HirLValue, HirLenSource, HirNodeId,
        HirRangeBinary, HirStmt, HirStmtKind, HirType, HirVariableDecl, IncDecOp, IndexSignedness,
        LocalId, RangeSignedness, ScalarSignedness,
    };

    use super::*;

    /// Element count whose `i32` payload (`HEAP_N * 4` bytes) sits above
    /// `STACK_ALLOC_BYTES_MAX` (32 KiB), so the buffer routes to a heap
    /// tier and `uninit_alloc` is allowed to drop its fill. A stack-tier
    /// buffer registers no scope-exit free, so the guard rejects the flip
    /// (see `stack_tier_buffer_keeps_calloc`).
    const HEAP_N: i128 = 20_000;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn bool_lit(b: bool) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Bool,
            HirExprKind::BoolLiteral(b),
        )
    }

    /// `if (cond) { continue; }` — a conditional `continue` that can
    /// skip the canonical store on some iterations.
    fn if_continue() -> HirStmt {
        HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: bool_lit(true),
                then_block: HirBlock::new(vec![HirStmt::new(HirStmtKind::Continue, sp())], sp()),
                else_arm: None,
            }),
            sp(),
        )
    }

    /// `idx++;` — mutating the induction variable inside the body.
    fn incr_idx(idx: u32) -> HirStmt {
        HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(
                HirNodeId::new(0),
                sp(),
                HirType::Unit,
                HirExprKind::IncDec(HirIncDecExpr {
                    target: HirLValue::Local(LocalId::new(idx)),
                    op: IncDecOp::PostInc,
                }),
            )),
            sp(),
        )
    }

    fn lit_int(v: i128) -> HirExpr {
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

    fn array_repeat_zero(count: i128) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::HeapOwned(Box::new(HirType::I32)),
            HirExprKind::ArrayRepeat {
                value: Box::new(lit_int(0)),
                count: Box::new(lit_int(count)),
                uninit_ok: false,
                strategy: HirAllocStrategy::default(),
                fill_byte: None,
                headered: false,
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

    /// `let vN : i32 = init;` — a scalar binding that touches no buffer.
    fn decl_scalar(local_id: u32, init: HirExpr) -> HirStmt {
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(local_id),
                name: format!("v{local_id}"),
                ty: HirType::I32,
                init: Some(init),
                mutability: Mutability::Mutable,
            }),
            sp(),
        )
    }

    fn for_of_inclusive(idx_local: u32, hi: i128, body: HirBlock) -> HirStmt {
        let range = HirRangeBinary {
            inclusive: true,
            lo: Box::new(lit_int(0)),
            hi: Box::new(lit_int(hi)),
            signedness: RangeSignedness::default(),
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
                bounds_prechecks: Vec::new(),
                has_outer_continue: false,
                meta: Default::default(),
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

    fn for_of_zero_to_n(idx_local: u32, count: i128, body: HirBlock) -> HirStmt {
        let range = HirRangeBinary {
            inclusive: false,
            lo: Box::new(lit_int(0)),
            hi: Box::new(lit_int(count)),
            signedness: RangeSignedness::default(),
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
                bounds_prechecks: Vec::new(),
                has_outer_continue: false,
                meta: Default::default(),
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
                decl(0, array_repeat_zero(HEAP_N)),
                for_of_zero_to_n(1, HEAP_N, body),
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
                decl(0, array_repeat_zero(HEAP_N)),
                for_of_zero_to_n(1, HEAP_N + 1, body),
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
                        idx_signedness: IndexSignedness::default(),
                        check: BoundsCheckPolicy::default(),
                        len_source: HirLenSource::Unknown,
                        bytes: AccessBytes::default(),
                    }),
                ),
            )],
            sp(),
        );
        let mut block = HirBlock::new(
            vec![
                decl(0, array_repeat_zero(HEAP_N)),
                for_of_zero_to_n(1, HEAP_N, body),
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
                            div: Default::default(),
                            signedness: ScalarSignedness::default(),
                            op: ArithOp::Add,
                            lhs: Box::new(local_expr(2)),
                            rhs: Box::new(lit_int(1)),
                            unified_ty: HirType::I32,
                            exactness: Default::default(),
                        }),
                    )),
                }),
            )),
            sp(),
        );
        let body = HirBlock::new(vec![other_assign, store_arr_idx(0, 1, lit_int(7))], sp());
        let mut block = HirBlock::new(
            vec![
                decl(0, array_repeat_zero(HEAP_N)),
                for_of_zero_to_n(1, HEAP_N, body),
            ],
            sp(),
        );
        scan_block(&mut block);
        assert_eq!(extract_uninit_ok(&block.stmts[0]), Some(true));
    }

    /// `let acc = 0;` sits between the buffer decl and its fill loop. It
    /// cannot observe the buffer, so the flip still applies.
    #[test]
    fn unrelated_stmt_between_decl_and_fill_still_matches() {
        let acc = decl_scalar(2, lit_int(0));
        let body = HirBlock::new(vec![store_arr_idx(0, 1, lit_int(7))], sp());
        let mut block = HirBlock::new(
            vec![
                decl(0, array_repeat_zero(HEAP_N)),
                acc,
                for_of_zero_to_n(1, HEAP_N, body),
            ],
            sp(),
        );
        scan_block(&mut block);
        assert_eq!(extract_uninit_ok(&block.stmts[0]), Some(true));
    }

    /// A statement between the decl and the fill that *reads* the buffer
    /// sees raw bytes — the zero-fill must be retained.
    #[test]
    fn stmt_reading_the_buffer_before_the_fill_keeps_calloc() {
        let read = HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(
                HirNodeId::new(0),
                sp(),
                HirType::I32,
                HirExprKind::Index(HirIndexExpr {
                    receiver: Box::new(local_expr(0)),
                    idx: Box::new(lit_int(0)),
                    idx_signedness: IndexSignedness::default(),
                    check: BoundsCheckPolicy::default(),
                    len_source: HirLenSource::Unknown,
                    bytes: AccessBytes::default(),
                }),
            )),
            sp(),
        );
        let body = HirBlock::new(vec![store_arr_idx(0, 1, lit_int(7))], sp());
        let mut block = HirBlock::new(
            vec![
                decl(0, array_repeat_zero(HEAP_N)),
                read,
                for_of_zero_to_n(1, HEAP_N, body),
            ],
            sp(),
        );
        scan_block(&mut block);
        assert_eq!(extract_uninit_ok(&block.stmts[0]), Some(false));
    }

    /// An early `return` between the decl and the fill means the fill may
    /// never run, leaving the buffer raw.
    #[test]
    fn diverting_stmt_before_the_fill_keeps_calloc() {
        let early_return = HirStmt::new(HirStmtKind::Return(Some(lit_int(0))), sp());
        let body = HirBlock::new(vec![store_arr_idx(0, 1, lit_int(7))], sp());
        let mut block = HirBlock::new(
            vec![
                decl(0, array_repeat_zero(HEAP_N)),
                early_return,
                for_of_zero_to_n(1, HEAP_N, body),
            ],
            sp(),
        );
        scan_block(&mut block);
        assert_eq!(extract_uninit_ok(&block.stmts[0]), Some(false));
    }

    /// `for (idx of 0..=N-1)` covers the same N elements as `0..N`.
    #[test]
    fn inclusive_range_to_count_minus_one_flips_flag() {
        let body = HirBlock::new(vec![store_arr_idx(0, 1, lit_int(7))], sp());
        let mut block = HirBlock::new(
            vec![
                decl(0, array_repeat_zero(HEAP_N)),
                for_of_inclusive(1, HEAP_N - 1, body),
            ],
            sp(),
        );
        scan_block(&mut block);
        assert_eq!(extract_uninit_ok(&block.stmts[0]), Some(true));
    }

    /// `for (idx of 0..=N)` writes one element past the buffer's cover
    /// proof — the exclusive bound would have been `N`, so `0..=N` is the
    /// wrong shape and the fill is retained.
    #[test]
    fn inclusive_range_to_count_keeps_calloc() {
        let body = HirBlock::new(vec![store_arr_idx(0, 1, lit_int(7))], sp());
        let mut block = HirBlock::new(
            vec![
                decl(0, array_repeat_zero(HEAP_N)),
                for_of_inclusive(1, HEAP_N, body),
            ],
            sp(),
        );
        scan_block(&mut block);
        assert_eq!(extract_uninit_ok(&block.stmts[0]), Some(false));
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
                decl(0, array_repeat_zero(HEAP_N)),
                for_of_zero_to_n(1, HEAP_N, body),
            ],
            sp(),
        );
        scan_block(&mut block);
        assert_eq!(extract_uninit_ok(&block.stmts[0]), Some(false));
    }

    /// `for (idx of 0..N) { if (c) { continue; } arr[idx] = v; }` — the
    /// `continue` skips the store on some iterations, so those elements
    /// stay raw heap. The zero-fill MUST be retained (DI-01).
    #[test]
    fn conditional_continue_keeps_calloc() {
        let body = HirBlock::new(vec![if_continue(), store_arr_idx(0, 1, lit_int(7))], sp());
        let mut block = HirBlock::new(
            vec![
                decl(0, array_repeat_zero(HEAP_N)),
                for_of_zero_to_n(1, HEAP_N, body),
            ],
            sp(),
        );
        scan_block(&mut block);
        assert_eq!(extract_uninit_ok(&block.stmts[0]), Some(false));
    }

    /// A plain straight-line fill loop (no control flow, no index
    /// mutation) IS exhaustive — the flag flips (DI-01 control case).
    #[test]
    fn straight_line_fill_flips_flag() {
        let body = HirBlock::new(vec![store_arr_idx(0, 1, lit_int(7))], sp());
        let mut block = HirBlock::new(
            vec![
                decl(0, array_repeat_zero(HEAP_N)),
                for_of_zero_to_n(1, HEAP_N, body),
            ],
            sp(),
        );
        scan_block(&mut block);
        assert_eq!(extract_uninit_ok(&block.stmts[0]), Some(true));
    }

    /// Mutating the induction index (`idx++`) breaks the "each index
    /// visited once" cover, so the zero-fill is retained (DI-01).
    #[test]
    fn mutated_index_keeps_calloc() {
        let body = HirBlock::new(vec![store_arr_idx(0, 1, lit_int(7)), incr_idx(1)], sp());
        let mut block = HirBlock::new(
            vec![
                decl(0, array_repeat_zero(HEAP_N)),
                for_of_zero_to_n(1, HEAP_N, body),
            ],
            sp(),
        );
        scan_block(&mut block);
        assert_eq!(extract_uninit_ok(&block.stmts[0]), Some(false));
    }

    /// A buffer whose `count * sizeof` stays within the stack tier
    /// (`i32[1000]` = 4000 bytes ≤ 32 KiB) registers no scope-exit free
    /// in `drop_insertion`. Flipping `uninit_ok` would make codegen
    /// `malloc` a buffer nobody frees — a leak. The guard must retain
    /// the fill even though the loop is an exhaustive cover.
    #[test]
    fn stack_tier_buffer_keeps_calloc() {
        const STACK_N: i128 = 1000;
        let body = HirBlock::new(vec![store_arr_idx(0, 1, lit_int(7))], sp());
        let mut block = HirBlock::new(
            vec![
                decl(0, array_repeat_zero(STACK_N)),
                for_of_zero_to_n(1, STACK_N, body),
            ],
            sp(),
        );
        scan_block(&mut block);
        assert_eq!(extract_uninit_ok(&block.stmts[0]), Some(false));
    }

    /// `arr[idx] = f();` — a store whose RHS is a call may throw / divert
    /// mid-fill, leaving the buffer tail as raw heap bytes. `block_can_divert`
    /// only sees diverting *statements*, not an exception propagated from the
    /// RHS, so the read-only gate is what retains the fill here.
    #[test]
    fn impure_store_rhs_keeps_calloc() {
        let call = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::Call(axle_hir::HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(0)),
                args: vec![local_expr(1)],
                callee_span: sp(),
                effect: CallEffect::default(),
            }),
        );
        let body = HirBlock::new(vec![store_arr_idx(0, 1, call)], sp());
        let mut block = HirBlock::new(
            vec![
                decl(0, array_repeat_zero(HEAP_N)),
                for_of_zero_to_n(1, HEAP_N, body),
            ],
            sp(),
        );
        scan_block(&mut block);
        assert_eq!(extract_uninit_ok(&block.stmts[0]), Some(false));
    }
}
