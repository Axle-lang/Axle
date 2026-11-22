//! Drop the zero-fill from `let arr = T[N];` and `let arr = new T[n];` when sema
//! proves a following fill loop overwrites every element: setting `uninit_ok` on
//! the `ArrayRepeat` lets codegen short-circuit `calloc` to plain `malloc`, and
//! stamping `DataInit::Unzeroed` on the `NewArray` drops its clearing pass
//! (or, on the huge tier, picks the allocation that promises no zeros), so the
//! whole buffer's write bandwidth is not paid twice.
//!
//! The match is narrow — a scalar fill loop whose range is the buffer's own
//! count (a literal, or a local or parameter nothing writes in between), an
//! unaliased buffer, a store at the loop body's top level, no nested
//! conditional — and anything outside it falls through. Each clause is a way
//! the proof could fail: a range that skips an index leaves an element
//! uninitialised, an aliased buffer may be read through the alias before the
//! fill completes, a store under a condition may not run on every iteration,
//! and a count that changed after the allocation makes the loop cover a
//! different number of slots than the buffer holds.
//!
//! The stored value is a read-only expression that never reads the buffer and
//! whose every call is a direct call to a function that declares no exception
//! and is not a coroutine ([`quiet_callees`]). A call that raises mid-fill would
//! leave the tail of the buffer raw for a `catch` to read; a trap aborts the
//! process and observes nothing. A method, trait dispatch, builtin, indirect or
//! imported callee names no single body to ask, so it keeps the zero-fill.
//!
//! A two-level nest `for (o of 0..A) { for (n of 0..B) { buf[o * B + n] = … } }`
//! over `A * B` elements is matched too ([`nest`]): the index is a bijection
//! onto the buffer, and the same body clauses hold for both levels.
//!
//! A `new T[n]` of owning elements is never matched: the store into a slot
//! nobody wrote would release a garbage previous occupant.
//!
//! A correctness pass first and a perf pass second: one false positive exposes
//! uninitialised memory to the program.
//!
//! Submodules: [`detect`] (the matcher), [`nest`] (the two-level matcher),
//! [`local_uses`] (the unaliased-buffer check), [`quiet_callees`] (the callees a
//! store may call).
//!
//! `uninit_ok` and `data_init` are stamps the allocator reads, written through
//! `HirStmt::set_declared_array_uninit_ok` by this pass (and, for `uninit_ok`,
//! by the calloc elision of `array_idioms`), so codegen never re-derives the
//! zero-fill decision.
//!
//! Dropping the fill also drops the zeroing the allocator otherwise provides,
//! so the proof must be exact: every element written before any read, on every
//! path the loop can take.

mod detect;
mod local_uses;
mod nest;
mod quiet_callees;

use std::collections::HashSet;

use axle_hir::visitor::{
    walk_hir_block_mut, walk_hir_function_mut, walk_hir_lambda_mut, HirVisitMut,
};
use axle_hir::{HirBlock, HirFunction, HirLambda, HirProgram, HirStmt, HirStmtKind, LocalId};

use axle_hir_facts::loops::counted::writes_to;
use axle_hir_facts::place::addr_taken::{self, AddressTaken};

use detect::{
    decl_new_array_target, decl_repeat_target, for_loop_writes_all, while_loop_writes_all,
    FillTarget,
};
use local_uses::{stmt_can_divert, stmt_references_local, stmts_mutate_binding};
use nest::nest_writes_all;
use quiet_callees::QuietCallees;

/// Public entry: scan every function body and flip `uninit_ok` on
/// every `ArrayRepeat` that matches the fill-loop pattern.
pub(in crate::hir_passes) fn run(program: &mut HirProgram) {
    let mut p = UnzeroedAllocPass {
        quiet: QuietCallees::collect(program),
        ..UnzeroedAllocPass::default()
    };
    p.visit_program(program);
}

/// The pass state: the bindings whose address the body being walked takes, and
/// the callees a fill's store may call. The address set is the whole body's, not
/// the block's, because a pointer taken before the allocation, in an enclosing
/// block, writes through to a count read after it. The callee set is the whole
/// program's, collected before the first rewrite: this pass changes no
/// function's exceptions, so it stays true throughout.
#[derive(Default)]
struct UnzeroedAllocPass {
    addr_taken: AddressTaken,
    quiet: QuietCallees,
}

impl HirVisitMut for UnzeroedAllocPass {
    fn visit_function(&mut self, function: &mut HirFunction) {
        self.addr_taken = addr_taken::collect(&function.body);
        walk_hir_function_mut(self, function);
    }

    fn visit_lambda(&mut self, lambda: &mut HirLambda) {
        self.addr_taken = addr_taken::collect(&lambda.body);
        walk_hir_lambda_mut(self, lambda);
    }

    fn visit_block(&mut self, block: &mut HirBlock) {
        // The pattern is local: only a consecutive `decl ; for` pair at this
        // same nesting level, never one split across a nested block.
        walk_hir_block_mut(self, block);
        scan_block(block, &self.addr_taken, &self.quiet);
    }
}

/// Walk `block.stmts` looking for a `decl … for` fill and rewrite the
/// matching `ArrayRepeat` in place when the fill loop is exhaustive.
fn scan_block(block: &mut HirBlock, addr_taken: &AddressTaken, quiet: &QuietCallees) {
    let n = block.stmts.len();
    if n < 2 {
        return;
    }
    // Collect indices to mutate, then mutate in a second pass — we
    // can't borrow the slice mutably while still scanning ahead.
    let mut to_mark: Vec<usize> = Vec::new();
    for i in 0..n - 1 {
        let Some(array) =
            decl_repeat_target(&block.stmts[i]).or_else(|| decl_new_array_target(&block.stmts[i]))
        else {
            continue;
        };
        if fill_loop_follows(&block.stmts[i + 1..], array, addr_taken, quiet) {
            to_mark.push(i);
        }
    }
    for i in to_mark {
        block.stmts[i].set_declared_array_uninit_ok();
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
///
/// A `while` needs where its counter starts, so the scan keeps the locals seen
/// declared as `0` and not written since ([`zero_inductions`]).
fn fill_loop_follows(
    rest: &[HirStmt],
    array: FillTarget,
    addr_taken: &AddressTaken,
    quiet: &QuietCallees,
) -> bool {
    let local = array.local;
    // A count whose address is taken anywhere can change behind the scan's back,
    // through a pointer it does not follow, so it is not the buffer's length.
    if array
        .count
        .binding()
        .is_some_and(|bound| addr_taken.holds(bound))
    {
        return false;
    }
    let mut zeroed: HashSet<LocalId> = HashSet::new();
    for stmt in rest {
        if for_loop_writes_all(stmt, array, quiet)
            || nest_writes_all(stmt, array, quiet)
            || while_loop_writes_all(stmt, array, &zeroed, addr_taken, quiet)
        {
            return true;
        }
        if stmt_references_local(stmt, local) || stmt_can_divert(stmt) {
            return false;
        }
        // A count read from a binding is the buffer's length only while it keeps
        // the value the allocation read.
        if array
            .count
            .binding()
            .is_some_and(|bound| stmts_mutate_binding(std::slice::from_ref(stmt), bound))
        {
            return false;
        }
        zero_inductions(&mut zeroed, stmt);
    }
    false
}

/// Update the set of locals known to hold `0`: drop every one `stmt` writes,
/// then add the one it declares as the literal `0`.
fn zero_inductions(zeroed: &mut HashSet<LocalId>, stmt: &HirStmt) {
    zeroed.retain(|&l| writes_to(l, std::slice::from_ref(stmt), &[]) == 0);
    let HirStmtKind::VariableDecl(decl) = &stmt.kind else {
        return;
    };
    if decl
        .init
        .as_ref()
        .is_some_and(|init| init.as_int_literal() == Some(0))
    {
        zeroed.insert(decl.local);
    }
}

#[cfg(test)]
mod tests {
    /// [`scan_block`] with the address-taken set of the block it scans, as a
    /// function body would have computed it.
    fn scan(block: &mut HirBlock) {
        scan_with(block, &QuietCallees::default());
    }

    /// [`scan`] over a program whose quiet functions are `quiet`.
    fn scan_with(block: &mut HirBlock, quiet: &QuietCallees) {
        let taken = addr_taken::collect(block);
        scan_block(block, &taken, quiet);
    }

    use axle_common::Mutability;
    use axle_diagnostics::Span;
    use axle_hir::{
        AccessBytes, ArithOp, BoundsCheckPolicy, CallEffect, CastKind, CmpOp, DataInit, FunctionId,
        HirAllocStrategy, HirArithBinary, HirAssignExpr, HirBlock, HirCallTarget, HirCastExpr,
        HirCmpBinary, HirExpr, HirExprKind, HirForOfStmt, HirForPattern, HirIfStmt, HirIncDecExpr,
        HirIndexExpr, HirLValue, HirLenSource, HirNewArray, HirNodeId, HirRangeBinary, HirStmt,
        HirStmtKind, HirType, HirVariableDecl, HirWhileStmt, IncDecOp, IndexSignedness, LocalId,
        ParamId, RangeSignedness, ScalarSignedness, Stamped,
    };

    use super::*;

    /// Element count whose `i32` payload (`HEAP_N * 4` bytes) sits above
    /// `STACK_ALLOC_BYTES_MAX` (32 KiB), so the buffer routes to a heap
    /// tier and `unzeroed_alloc` is allowed to drop its fill. A stack-tier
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
                count_proof: Default::default(),
                data_init: Default::default(),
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
        scan(&mut block);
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
        scan(&mut block);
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
                        check: Stamped::conservative(BoundsCheckPolicy::Checked),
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
        scan(&mut block);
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
        scan(&mut block);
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
        scan(&mut block);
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
                    check: Stamped::conservative(BoundsCheckPolicy::Checked),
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
        scan(&mut block);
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
        scan(&mut block);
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
        scan(&mut block);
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
        scan(&mut block);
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
        scan(&mut block);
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
        scan(&mut block);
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
        scan(&mut block);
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
        scan(&mut block);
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
        scan(&mut block);
        assert_eq!(extract_uninit_ok(&block.stmts[0]), Some(false));
    }

    /// The callee every call fixture names.
    const CALLEE: u32 = 0;

    /// `callee(args…)` over the given target.
    fn call_of(target: HirCallTarget, args: Vec<HirExpr>) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::Call(axle_hir::HirCallExpr {
                target,
                args,
                callee_span: sp(),
                effect: CallEffect::default(),
            }),
        )
    }

    /// `callee(idx)` by name.
    fn direct_call_on_index() -> HirExpr {
        call_of(
            HirCallTarget::Function(FunctionId::new(CALLEE)),
            vec![local_expr(1)],
        )
    }

    /// `for (idx of 0..N) arr[idx] = <rhs>;` over a zero-filled buffer, scanned
    /// with `quiet` as the program's quiet callees.
    fn fill_through(rhs: HirExpr, quiet: &QuietCallees) -> Option<bool> {
        let body = HirBlock::new(vec![store_arr_idx(0, 1, rhs)], sp());
        let mut block = HirBlock::new(
            vec![
                decl(0, array_repeat_zero(HEAP_N)),
                for_of_zero_to_n(1, HEAP_N, body),
            ],
            sp(),
        );
        scan_with(&mut block, quiet);
        extract_uninit_ok(&block.stmts[0])
    }

    /// `arr[idx] = f();` — a store whose RHS calls a function that may throw
    /// mid-fill leaves the buffer tail as raw heap bytes. `block_can_divert`
    /// only sees diverting *statements*, not an exception propagated from the
    /// RHS, so the callee gate is what retains the fill here: the callee is not
    /// among the quiet ones.
    #[test]
    fn impure_store_rhs_keeps_calloc() {
        let unvouched = QuietCallees::default();
        assert_eq!(
            fill_through(direct_call_on_index(), &unvouched),
            Some(false)
        );
    }

    /// A fill through a call to a function that cannot raise or suspend is
    /// exhaustive: the call returns, so the store runs on every iteration.
    #[test]
    fn test_unzeroed_alloc_store_through_quiet_call_flips_flag() {
        let quiet = QuietCallees::of(&[FunctionId::new(CALLEE)]);
        assert_eq!(fill_through(direct_call_on_index(), &quiet), Some(true));
    }

    /// Calls nest: a quiet call over a quiet call is as quiet as either.
    #[test]
    fn test_unzeroed_alloc_store_through_nested_quiet_calls_flips_flag() {
        let quiet = QuietCallees::of(&[FunctionId::new(CALLEE)]);
        let nested = call_of(
            HirCallTarget::Function(FunctionId::new(CALLEE)),
            vec![direct_call_on_index()],
        );
        assert_eq!(fill_through(nested, &quiet), Some(true));
    }

    /// One loud callee anywhere in the RHS spoils the proof, however quiet the
    /// rest.
    #[test]
    fn test_unzeroed_alloc_store_through_loud_call_inside_quiet_call_keeps_calloc() {
        const LOUD: u32 = 5;
        let quiet = QuietCallees::of(&[FunctionId::new(CALLEE)]);
        let loud = call_of(HirCallTarget::Function(FunctionId::new(LOUD)), Vec::new());
        let nested = call_of(HirCallTarget::Function(FunctionId::new(CALLEE)), vec![loud]);
        assert_eq!(fill_through(nested, &quiet), Some(false));
    }

    /// A call through a function value names no body, so the quiet set cannot
    /// vouch for it.
    #[test]
    fn test_unzeroed_alloc_store_through_indirect_call_keeps_calloc() {
        let quiet = QuietCallees::of(&[FunctionId::new(CALLEE)]);
        let indirect = call_of(HirCallTarget::Indirect(Box::new(local_expr(2))), Vec::new());
        assert_eq!(fill_through(indirect, &quiet), Some(false));
    }

    /// A method call may run an override the quiet set never saw.
    #[test]
    fn test_unzeroed_alloc_store_through_method_call_keeps_calloc() {
        let quiet = QuietCallees::of(&[FunctionId::new(CALLEE)]);
        let method = call_of(
            HirCallTarget::Method {
                class: axle_hir::TypeId::new(1),
                method: axle_hir::MethodId::new(0),
            },
            vec![local_expr(2)],
        );
        assert_eq!(fill_through(method, &quiet), Some(false));
    }

    /// Passing the buffer to a quiet callee lets it read the raw bytes.
    #[test]
    fn test_unzeroed_alloc_store_passing_the_buffer_to_a_quiet_call_keeps_calloc() {
        let quiet = QuietCallees::of(&[FunctionId::new(CALLEE)]);
        let passes_buffer = call_of(
            HirCallTarget::Function(FunctionId::new(CALLEE)),
            vec![local_expr(0)],
        );
        assert_eq!(fill_through(passes_buffer, &quiet), Some(false));
    }

    /// The same proof through a counted `while`.
    #[test]
    fn test_unzeroed_alloc_while_store_through_quiet_call_flips_flag() {
        let quiet = QuietCallees::of(&[FunctionId::new(CALLEE)]);
        let mut block = HirBlock::new(
            vec![
                decl(0, array_repeat_zero(HEAP_N)),
                decl_scalar(1, lit_int(0)),
                while_below(1, HEAP_N, vec![store_arr_idx(0, 1, direct_call_on_index())]),
            ],
            sp(),
        );
        scan_with(&mut block, &quiet);
        assert_eq!(extract_uninit_ok(&block.stmts[0]), Some(true));
    }

    /// `while (idx < count) { …prefix; idx++ }`.
    fn while_below(idx: u32, count: i128, mut prefix: Vec<HirStmt>) -> HirStmt {
        prefix.push(incr_idx(idx));
        HirStmt::new(
            HirStmtKind::While(HirWhileStmt {
                condition: HirExpr::new(
                    HirNodeId::new(0),
                    sp(),
                    HirType::Bool,
                    HirExprKind::CmpBinary(HirCmpBinary {
                        op: CmpOp::Less,
                        lhs: Box::new(local_expr(idx)),
                        rhs: Box::new(lit_int(count)),
                        unified_ty: HirType::I32,
                        signedness: Default::default(),
                    }),
                ),
                body: HirBlock::new(prefix, sp()),
                bounds_prechecks: Vec::new(),
                meta: Default::default(),
            }),
            sp(),
        )
    }

    /// A counted `while` that writes every element flips the flag.
    #[test]
    fn test_unzeroed_alloc_while_fill_from_zero_flips_flag() {
        let mut block = HirBlock::new(
            vec![
                decl(0, array_repeat_zero(HEAP_N)),
                decl_scalar(1, lit_int(0)),
                while_below(1, HEAP_N, vec![store_arr_idx(0, 1, lit_int(7))]),
            ],
            sp(),
        );
        scan(&mut block);
        assert_eq!(extract_uninit_ok(&block.stmts[0]), Some(true));
    }

    /// A counter starting at 1 leaves element 0 unwritten.
    #[test]
    fn test_unzeroed_alloc_while_fill_from_one_keeps_calloc() {
        let mut block = HirBlock::new(
            vec![
                decl(0, array_repeat_zero(HEAP_N)),
                decl_scalar(1, lit_int(1)),
                while_below(1, HEAP_N, vec![store_arr_idx(0, 1, lit_int(7))]),
            ],
            sp(),
        );
        scan(&mut block);
        assert_eq!(extract_uninit_ok(&block.stmts[0]), Some(false));
    }

    /// A write to the counter between its `0` and the loop moves its start.
    #[test]
    fn test_unzeroed_alloc_while_fill_after_counter_rewrite_keeps_calloc() {
        let rewrite = HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(
                HirNodeId::new(0),
                sp(),
                HirType::Unit,
                HirExprKind::Assign(HirAssignExpr {
                    target: HirLValue::Local(LocalId::new(1)),
                    value: Box::new(lit_int(5)),
                }),
            )),
            sp(),
        );
        let mut block = HirBlock::new(
            vec![
                decl(0, array_repeat_zero(HEAP_N)),
                decl_scalar(1, lit_int(0)),
                rewrite,
                while_below(1, HEAP_N, vec![store_arr_idx(0, 1, lit_int(7))]),
            ],
            sp(),
        );
        scan(&mut block);
        assert_eq!(extract_uninit_ok(&block.stmts[0]), Some(false));
    }

    /// A bound other than the buffer's count.
    #[test]
    fn test_unzeroed_alloc_while_fill_with_other_bound_keeps_calloc() {
        let mut block = HirBlock::new(
            vec![
                decl(0, array_repeat_zero(HEAP_N)),
                decl_scalar(1, lit_int(0)),
                while_below(1, HEAP_N - 1, vec![store_arr_idx(0, 1, lit_int(7))]),
            ],
            sp(),
        );
        scan(&mut block);
        assert_eq!(extract_uninit_ok(&block.stmts[0]), Some(false));
    }

    /// A `continue` ahead of the store skips it.
    #[test]
    fn test_unzeroed_alloc_while_fill_with_conditional_continue_keeps_calloc() {
        let mut block = HirBlock::new(
            vec![
                decl(0, array_repeat_zero(HEAP_N)),
                decl_scalar(1, lit_int(0)),
                while_below(
                    1,
                    HEAP_N,
                    vec![if_continue(), store_arr_idx(0, 1, lit_int(7))],
                ),
            ],
            sp(),
        );
        scan(&mut block);
        assert_eq!(extract_uninit_ok(&block.stmts[0]), Some(false));
    }

    // ---- `new T[n]` ------------------------------------------------------

    /// The count binding every `new T[n]` fixture reads.
    const COUNT_LOCAL: u32 = 2;

    fn new_array_of(elem: HirType, count: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::HeapOwned(Box::new(elem.clone())),
            HirExprKind::NewArray(HirNewArray {
                elem,
                count: Box::new(count),
                strategy: HirAllocStrategy::default(),
                count_proof: Box::default(),
                data_init: DataInit::default(),
                supersedes: None,
                confinement: Default::default(),
            }),
        )
    }

    fn param_expr(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::Param(ParamId::new(id)),
        )
    }

    /// `for (idx of 0..hi) body`, the upper bound being any expression.
    fn for_of_zero_to(idx_local: u32, hi: HirExpr, inclusive: bool, body: HirBlock) -> HirStmt {
        let range = HirRangeBinary {
            inclusive,
            lo: Box::new(lit_int(0)),
            hi: Box::new(hi),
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

    fn extract_data_init(stmt: &HirStmt) -> Option<DataInit> {
        let HirStmtKind::VariableDecl(d) = &stmt.kind else {
            return None;
        };
        let HirExprKind::NewArray(m) = &d.init.as_ref()?.kind else {
            return None;
        };
        Some(m.data_init)
    }

    fn fill_body() -> HirBlock {
        HirBlock::new(vec![store_arr_idx(0, 1, lit_int(7))], sp())
    }

    /// `let a = new i32[N]; for (i of 0..N) a[i] = 7;` — the literal-count
    /// fill leaves nothing for the zeros to protect.
    #[test]
    fn test_new_array_literal_count_full_fill_is_uninitialised() {
        let mut block = HirBlock::new(
            vec![
                decl(0, new_array_of(HirType::I32, lit_int(HEAP_N))),
                for_of_zero_to_n(1, HEAP_N, fill_body()),
            ],
            sp(),
        );
        scan(&mut block);
        assert_eq!(extract_data_init(&block.stmts[0]), Some(DataInit::Unzeroed));
    }

    /// `let a = new i32[n]; for (i of 0..n) a[i] = 7;` — the dynamic case the
    /// literal matcher could not reach.
    #[test]
    fn test_new_array_local_count_full_fill_is_uninitialised() {
        let mut block = HirBlock::new(
            vec![
                decl_scalar(COUNT_LOCAL, lit_int(HEAP_N)),
                decl(0, new_array_of(HirType::I32, local_expr(COUNT_LOCAL))),
                for_of_zero_to(1, local_expr(COUNT_LOCAL), false, fill_body()),
            ],
            sp(),
        );
        scan(&mut block);
        assert_eq!(extract_data_init(&block.stmts[1]), Some(DataInit::Unzeroed));
    }

    /// `count as i64` over the `i32` binding the fill loop is bounded by.
    fn count_cast_to(to: HirType, kind: CastKind) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            to.clone(),
            HirExprKind::Cast(HirCastExpr {
                expr: Box::new(local_expr(COUNT_LOCAL)),
                to,
                kind,
                narrowing_fit: Default::default(),
                signedness: ScalarSignedness::Signed,
            }),
        )
    }

    /// `new i32[n as i64]` filled by `0..n`: the widening keeps the value the
    /// loop bound is matched against, so the fill covers every slot.
    #[test]
    fn test_new_array_widened_count_full_fill_is_uninitialised() {
        let count = count_cast_to(HirType::I64, CastKind::IntWidening);
        let mut block = HirBlock::new(
            vec![
                decl_scalar(COUNT_LOCAL, lit_int(HEAP_N)),
                decl(0, new_array_of(HirType::I32, count)),
                for_of_zero_to(1, local_expr(COUNT_LOCAL), false, fill_body()),
            ],
            sp(),
        );
        scan(&mut block);
        assert_eq!(extract_data_init(&block.stmts[1]), Some(DataInit::Unzeroed));
    }

    /// `new i32[n as i8]` filled by `0..n`: the truncation may wrap, so the
    /// buffer can hold fewer or more slots than the loop visits.
    #[test]
    fn test_new_array_truncated_count_keeps_zeroed() {
        let count = count_cast_to(HirType::I8, CastKind::IntTruncation);
        let mut block = HirBlock::new(
            vec![
                decl_scalar(COUNT_LOCAL, lit_int(HEAP_N)),
                decl(0, new_array_of(HirType::I32, count)),
                for_of_zero_to(1, local_expr(COUNT_LOCAL), false, fill_body()),
            ],
            sp(),
        );
        scan(&mut block);
        assert_ne!(extract_data_init(&block.stmts[1]), Some(DataInit::Unzeroed));
    }

    /// The same shape over a parameter, the commonest source of a count.
    #[test]
    fn test_new_array_param_count_full_fill_is_uninitialised() {
        let mut block = HirBlock::new(
            vec![
                decl(0, new_array_of(HirType::I32, param_expr(0))),
                for_of_zero_to(1, param_expr(0), false, fill_body()),
            ],
            sp(),
        );
        scan(&mut block);
        assert_eq!(extract_data_init(&block.stmts[0]), Some(DataInit::Unzeroed));
    }

    /// The count changes after the allocation: `0..n` no longer visits the
    /// slots the buffer holds, so the zeros stay.
    #[test]
    fn test_new_array_count_written_before_the_loop_keeps_zeroed() {
        let mut block = HirBlock::new(
            vec![
                decl_scalar(COUNT_LOCAL, lit_int(HEAP_N)),
                decl(0, new_array_of(HirType::I32, local_expr(COUNT_LOCAL))),
                incr_idx(COUNT_LOCAL),
                for_of_zero_to(1, local_expr(COUNT_LOCAL), false, fill_body()),
            ],
            sp(),
        );
        scan(&mut block);
        assert_eq!(extract_data_init(&block.stmts[1]), Some(DataInit::Zeroed));
    }

    /// A body that rewrites the bound breaks the same proof from inside.
    #[test]
    fn test_new_array_count_written_in_the_body_keeps_zeroed() {
        let body = HirBlock::new(
            vec![store_arr_idx(0, 1, lit_int(7)), incr_idx(COUNT_LOCAL)],
            sp(),
        );
        let mut block = HirBlock::new(
            vec![
                decl_scalar(COUNT_LOCAL, lit_int(HEAP_N)),
                decl(0, new_array_of(HirType::I32, local_expr(COUNT_LOCAL))),
                for_of_zero_to(1, local_expr(COUNT_LOCAL), false, body),
            ],
            sp(),
        );
        scan(&mut block);
        assert_eq!(extract_data_init(&block.stmts[1]), Some(DataInit::Zeroed));
    }

    /// A loop bounded by another binding covers an unrelated number of slots.
    #[test]
    fn test_new_array_other_bound_keeps_zeroed() {
        const OTHER_LOCAL: u32 = 3;
        let mut block = HirBlock::new(
            vec![
                decl_scalar(COUNT_LOCAL, lit_int(HEAP_N)),
                decl_scalar(OTHER_LOCAL, lit_int(HEAP_N)),
                decl(0, new_array_of(HirType::I32, local_expr(COUNT_LOCAL))),
                for_of_zero_to(1, local_expr(OTHER_LOCAL), false, fill_body()),
            ],
            sp(),
        );
        scan(&mut block);
        assert_eq!(extract_data_init(&block.stmts[2]), Some(DataInit::Zeroed));
    }

    /// `0..=n` visits one slot too many over a binding, and `n - 1` is not a
    /// bare read to compare with, so the matcher declines.
    #[test]
    fn test_new_array_inclusive_binding_bound_keeps_zeroed() {
        let mut block = HirBlock::new(
            vec![
                decl_scalar(COUNT_LOCAL, lit_int(HEAP_N)),
                decl(0, new_array_of(HirType::I32, local_expr(COUNT_LOCAL))),
                for_of_zero_to(1, local_expr(COUNT_LOCAL), true, fill_body()),
            ],
            sp(),
        );
        scan(&mut block);
        assert_eq!(extract_data_init(&block.stmts[1]), Some(DataInit::Zeroed));
    }

    /// An owning element keeps its zeros: the store would release whatever
    /// garbage the slot held.
    #[test]
    fn test_new_array_owning_element_keeps_zeroed() {
        let mut block = HirBlock::new(
            vec![
                decl(0, new_array_of(HirType::String, lit_int(HEAP_N))),
                for_of_zero_to_n(1, HEAP_N, fill_body()),
            ],
            sp(),
        );
        scan(&mut block);
        assert_eq!(extract_data_init(&block.stmts[0]), Some(DataInit::Zeroed));
    }

    // ---- adversarial fill shapes ----------------------------------------

    /// `let arr : T[] = T[count](value);` — a repeat fill of `value`.
    fn array_repeat_of(value: HirExpr, count: i128) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::HeapOwned(Box::new(HirType::I32)),
            HirExprKind::ArrayRepeat {
                value: Box::new(value),
                count: Box::new(lit_int(count)),
                uninit_ok: false,
                strategy: HirAllocStrategy::default(),
                fill_byte: None,
                headered: false,
                count_proof: Default::default(),
                data_init: Default::default(),
            },
        )
    }

    /// `for (idx of lo..hi) body` with literal bounds.
    fn for_of_range(idx_local: u32, lo: i128, hi: i128, body: HirBlock) -> HirStmt {
        let range = HirRangeBinary {
            inclusive: false,
            lo: Box::new(lit_int(lo)),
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

    /// `arr[idx] = value;` with an arbitrary index expression.
    fn store_arr_at(arr: u32, idx: HirExpr, value: HirExpr) -> HirStmt {
        HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(
                HirNodeId::new(0),
                sp(),
                HirType::Unit,
                HirExprKind::Assign(HirAssignExpr {
                    target: HirLValue::Index {
                        receiver: Box::new(local_expr(arr)),
                        idx: Box::new(idx),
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

    /// `arr[0]` read as a value.
    fn index_read_of(arr: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::Index(HirIndexExpr {
                receiver: Box::new(local_expr(arr)),
                idx: Box::new(lit_int(0)),
                idx_signedness: IndexSignedness::default(),
                check: Stamped::conservative(BoundsCheckPolicy::Checked),
                len_source: HirLenSource::Unknown,
                bytes: AccessBytes::default(),
            }),
        )
    }

    /// `if (true) { then }` with one statement in the then-branch.
    fn if_true(then: HirStmt) -> HirStmt {
        HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: bool_lit(true),
                then_block: HirBlock::new(vec![then], sp()),
                else_arm: None,
            }),
            sp(),
        )
    }

    /// `return 0;`
    fn return_zero() -> HirStmt {
        HirStmt::new(HirStmtKind::Return(Some(lit_int(0))), sp())
    }

    /// `0..N-1` leaves the last element unwritten, so the zero-fill stays.
    #[test]
    fn test_unzeroed_alloc_exclusive_range_short_by_one_keeps_calloc() {
        let mut block = HirBlock::new(
            vec![
                decl(0, array_repeat_zero(HEAP_N)),
                for_of_zero_to_n(1, HEAP_N - 1, fill_body()),
            ],
            sp(),
        );
        scan(&mut block);
        assert_eq!(extract_uninit_ok(&block.stmts[0]), Some(false));
    }

    /// `1..N` never writes element 0, which the zero-fill must keep zeroed.
    #[test]
    fn test_unzeroed_alloc_range_starting_above_zero_keeps_calloc() {
        let mut block = HirBlock::new(
            vec![
                decl(0, array_repeat_zero(HEAP_N)),
                for_of_range(1, 1, HEAP_N, fill_body()),
            ],
            sp(),
        );
        scan(&mut block);
        assert_eq!(extract_uninit_ok(&block.stmts[0]), Some(false));
    }

    /// A negative count names no buffer at all: the allocation keeps the
    /// default zeroed data, and the loop over `0..-1` is not matched.
    #[test]
    fn test_unzeroed_alloc_negative_literal_count_keeps_zeroed() {
        let mut block = HirBlock::new(
            vec![
                decl(0, new_array_of(HirType::I32, lit_int(-1))),
                for_of_zero_to_n(1, -1, fill_body()),
            ],
            sp(),
        );
        scan(&mut block);
        assert_eq!(extract_data_init(&block.stmts[0]), Some(DataInit::Zeroed));
    }

    /// Only a zero-byte repeat is matched: a non-zero fill value keeps its
    /// fill, so the matcher does not drop a repeat it did not model.
    #[test]
    fn test_unzeroed_alloc_nonzero_repeat_fill_keeps_calloc() {
        let mut block = HirBlock::new(
            vec![
                decl(0, array_repeat_of(lit_int(7), HEAP_N)),
                for_of_zero_to_n(1, HEAP_N, fill_body()),
            ],
            sp(),
        );
        scan(&mut block);
        assert_eq!(extract_uninit_ok(&block.stmts[0]), Some(false));
    }

    /// A `break` in the fill body can skip the store on some iteration.
    #[test]
    fn test_unzeroed_alloc_break_in_fill_body_keeps_calloc() {
        let body = HirBlock::new(
            vec![
                store_arr_idx(0, 1, lit_int(7)),
                HirStmt::new(HirStmtKind::Break, sp()),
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
        scan(&mut block);
        assert_eq!(extract_uninit_ok(&block.stmts[0]), Some(false));
    }

    /// A `return` in the fill body leaves the loop before every index is stored.
    #[test]
    fn test_unzeroed_alloc_return_in_fill_body_keeps_calloc() {
        let body = HirBlock::new(vec![return_zero(), store_arr_idx(0, 1, lit_int(7))], sp());
        let mut block = HirBlock::new(
            vec![
                decl(0, array_repeat_zero(HEAP_N)),
                for_of_zero_to_n(1, HEAP_N, body),
            ],
            sp(),
        );
        scan(&mut block);
        assert_eq!(extract_uninit_ok(&block.stmts[0]), Some(false));
    }

    /// An early `return` nested inside an `if` between the decl and the fill
    /// still prevents the fill, so the scan must look inside the branch.
    #[test]
    fn test_unzeroed_alloc_nested_return_before_fill_keeps_calloc() {
        let mut block = HirBlock::new(
            vec![
                decl(0, array_repeat_zero(HEAP_N)),
                if_true(return_zero()),
                for_of_zero_to_n(1, HEAP_N, fill_body()),
            ],
            sp(),
        );
        scan(&mut block);
        assert_eq!(extract_uninit_ok(&block.stmts[0]), Some(false));
    }

    /// A read of the buffer nested inside an `if` before the fill observes the
    /// raw bytes, so the scan must look inside the branch for it too.
    #[test]
    fn test_unzeroed_alloc_nested_read_before_fill_keeps_calloc() {
        let read = HirStmt::new(HirStmtKind::Expression(index_read_of(0)), sp());
        let mut block = HirBlock::new(
            vec![
                decl(0, array_repeat_zero(HEAP_N)),
                if_true(read),
                for_of_zero_to_n(1, HEAP_N, fill_body()),
            ],
            sp(),
        );
        scan(&mut block);
        assert_eq!(extract_uninit_ok(&block.stmts[0]), Some(false));
    }

    /// A tail value that reads the buffer observes elements the fill has not
    /// reached, so it refuses the proof.
    #[test]
    fn test_unzeroed_alloc_tail_reads_buffer_keeps_calloc() {
        let mut body = HirBlock::new(vec![store_arr_idx(0, 1, lit_int(7))], sp());
        body.result = Some(Box::new(index_read_of(0)));
        let mut block = HirBlock::new(
            vec![
                decl(0, array_repeat_zero(HEAP_N)),
                for_of_zero_to_n(1, HEAP_N, body),
            ],
            sp(),
        );
        scan(&mut block);
        assert_eq!(extract_uninit_ok(&block.stmts[0]), Some(false));
    }

    /// `idx++` as the body's tail expression rewrites the induction variable
    /// outside `body.stmts`, so the statement-only scan would miss it.
    #[test]
    fn test_unzeroed_alloc_tail_mutates_induction_keeps_calloc() {
        let mut body = HirBlock::new(vec![store_arr_idx(0, 1, lit_int(7))], sp());
        body.result = Some(Box::new(HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::IncDec(HirIncDecExpr {
                target: HirLValue::Local(LocalId::new(1)),
                op: IncDecOp::PostInc,
            }),
        )));
        let mut block = HirBlock::new(
            vec![
                decl(0, array_repeat_zero(HEAP_N)),
                for_of_zero_to_n(1, HEAP_N, body),
            ],
            sp(),
        );
        scan(&mut block);
        assert_eq!(extract_uninit_ok(&block.stmts[0]), Some(false));
    }

    /// `&idx` in the body lets a store move the index, so the `0..N` cover no
    /// longer proves each element is written once.
    #[test]
    fn test_unzeroed_alloc_address_of_induction_in_body_keeps_calloc() {
        let take_address = HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(
                HirNodeId::new(0),
                sp(),
                HirType::I32,
                HirExprKind::AddrOf(Box::new(local_expr(1))),
            )),
            sp(),
        );
        let body = HirBlock::new(vec![store_arr_idx(0, 1, lit_int(7)), take_address], sp());
        let mut block = HirBlock::new(
            vec![
                decl(0, array_repeat_zero(HEAP_N)),
                for_of_zero_to_n(1, HEAP_N, body),
            ],
            sp(),
        );
        scan(&mut block);
        assert_eq!(extract_uninit_ok(&block.stmts[0]), Some(false));
    }

    /// A fill whose body rewrites its own count parameter covers a different
    /// number of slots than the allocation holds.
    #[test]
    fn test_new_array_param_count_written_in_body_keeps_zeroed() {
        let rewrite_count = HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(
                HirNodeId::new(0),
                sp(),
                HirType::Unit,
                HirExprKind::Assign(HirAssignExpr {
                    target: HirLValue::Param(ParamId::new(0)),
                    value: Box::new(lit_int(5)),
                }),
            )),
            sp(),
        );
        let body = HirBlock::new(vec![store_arr_idx(0, 1, lit_int(7)), rewrite_count], sp());
        let mut block = HirBlock::new(
            vec![
                decl(0, new_array_of(HirType::I32, param_expr(0))),
                for_of_zero_to(1, param_expr(0), false, body),
            ],
            sp(),
        );
        scan(&mut block);
        assert_eq!(extract_data_init(&block.stmts[0]), Some(DataInit::Zeroed));
    }

    /// A count whose address is taken before the allocation can change through
    /// a pointer the scan does not follow, so it is not the buffer's length.
    #[test]
    fn test_new_array_count_address_taken_before_decl_keeps_zeroed() {
        let take_address = HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(
                HirNodeId::new(0),
                sp(),
                HirType::Unit,
                HirExprKind::AddrOf(Box::new(local_expr(COUNT_LOCAL))),
            )),
            sp(),
        );
        let mut block = HirBlock::new(
            vec![
                decl_scalar(COUNT_LOCAL, lit_int(HEAP_N)),
                take_address,
                decl(0, new_array_of(HirType::I32, local_expr(COUNT_LOCAL))),
                for_of_zero_to(1, local_expr(COUNT_LOCAL), false, fill_body()),
            ],
            sp(),
        );
        scan(&mut block);
        assert_eq!(extract_data_init(&block.stmts[2]), Some(DataInit::Zeroed));
    }

    /// A loop that fills a different buffer covers none of this one.
    #[test]
    fn test_unzeroed_alloc_fill_of_another_buffer_keeps_calloc() {
        let mut block = HirBlock::new(
            vec![
                decl(0, array_repeat_zero(HEAP_N)),
                for_of_zero_to_n(
                    1,
                    HEAP_N,
                    HirBlock::new(vec![store_arr_idx(2, 1, lit_int(7))], sp()),
                ),
            ],
            sp(),
        );
        scan(&mut block);
        assert_eq!(extract_uninit_ok(&block.stmts[0]), Some(false));
    }

    /// A second store through a literal index is a write the cover proof does
    /// not model, so it refuses the match even beside the canonical store.
    #[test]
    fn test_unzeroed_alloc_literal_store_beside_fill_keeps_calloc() {
        let literal_store = store_arr_at(0, lit_int(0), lit_int(9));
        let body = HirBlock::new(vec![store_arr_idx(0, 1, lit_int(7)), literal_store], sp());
        let mut block = HirBlock::new(
            vec![
                decl(0, array_repeat_zero(HEAP_N)),
                for_of_zero_to_n(1, HEAP_N, body),
            ],
            sp(),
        );
        scan(&mut block);
        assert_eq!(extract_uninit_ok(&block.stmts[0]), Some(false));
    }

    // ---- two-level nests -------------------------------------------------

    /// Outer extent of every nest fixture; `ROWS * COLUMNS` is `HEAP_N`.
    const ROWS: i128 = 200;
    /// Inner extent, and the stride of a well-formed row-major index.
    const COLUMNS: i128 = 100;
    /// The outer induction, the inner induction and the index alias.
    const ROW_LOCAL: u32 = 1;
    const COLUMN_LOCAL: u32 = 3;
    const ALIAS_LOCAL: u32 = 4;

    /// `lhs op rhs` over `ty`.
    fn arith_of(op: ArithOp, lhs: HirExpr, rhs: HirExpr, ty: HirType) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            ty.clone(),
            HirExprKind::ArithBinary(HirArithBinary {
                div: Default::default(),
                signedness: ScalarSignedness::default(),
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                unified_ty: ty,
                exactness: Default::default(),
            }),
        )
    }

    /// `row * stride + column` over `ty`.
    fn cell_index_over(stride: i128, ty: HirType) -> HirExpr {
        let row_start = arith_of(
            ArithOp::Mul,
            local_expr(ROW_LOCAL),
            lit_int(stride),
            ty.clone(),
        );
        arith_of(ArithOp::Add, row_start, local_expr(COLUMN_LOCAL), ty)
    }

    fn cell_index(stride: i128) -> HirExpr {
        cell_index_over(stride, HirType::I32)
    }

    /// `for (row of 0..rows) { for (column of 0..columns) inner }` plus whatever
    /// `outer_extra` puts ahead of the inner loop in the outer body.
    fn nest_of(
        rows: i128,
        columns: i128,
        outer_extra: Vec<HirStmt>,
        inner: Vec<HirStmt>,
    ) -> HirStmt {
        let mut outer = outer_extra;
        outer.push(for_of_zero_to_n(
            COLUMN_LOCAL,
            columns,
            HirBlock::new(inner, sp()),
        ));
        for_of_zero_to_n(ROW_LOCAL, rows, HirBlock::new(outer, sp()))
    }

    /// `let alias = <init>;` over an immutable or mutable binding.
    fn alias_decl(init: HirExpr, mutability: Mutability) -> HirStmt {
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(ALIAS_LOCAL),
                name: "alias".to_string(),
                ty: HirType::I32,
                init: Some(init),
                mutability,
            }),
            sp(),
        )
    }

    /// The buffer decl followed by `nest`, scanned.
    fn flag_after_nest(nest: HirStmt) -> Option<bool> {
        let mut block = HirBlock::new(vec![decl(0, array_repeat_zero(HEAP_N)), nest], sp());
        scan(&mut block);
        extract_uninit_ok(&block.stmts[0])
    }

    /// `buf[row * COLUMNS + column] = 7` over every cell, once.
    #[test]
    fn test_unzeroed_alloc_full_cover_nest_flips_flag() {
        let store = store_arr_at(0, cell_index(COLUMNS), lit_int(7));
        let nest = nest_of(ROWS, COLUMNS, Vec::new(), vec![store]);
        assert_eq!(flag_after_nest(nest), Some(true));
    }

    /// `column + COLUMNS * row` names the same cells.
    #[test]
    fn test_unzeroed_alloc_nest_swapped_operands_flips_flag() {
        let row_start = arith_of(
            ArithOp::Mul,
            lit_int(COLUMNS),
            local_expr(ROW_LOCAL),
            HirType::I32,
        );
        let index = arith_of(
            ArithOp::Add,
            local_expr(COLUMN_LOCAL),
            row_start,
            HirType::I32,
        );
        let nest = nest_of(
            ROWS,
            COLUMNS,
            Vec::new(),
            vec![store_arr_at(0, index, lit_int(7))],
        );
        assert_eq!(flag_after_nest(nest), Some(true));
    }

    /// `let alias = row * COLUMNS + column; buf[alias] = 7;` is the same store.
    #[test]
    fn test_unzeroed_alloc_nest_through_immutable_alias_flips_flag() {
        let inner = vec![
            alias_decl(cell_index(COLUMNS), Mutability::Immutable),
            store_arr_idx(0, ALIAS_LOCAL, lit_int(7)),
        ];
        let nest = nest_of(ROWS, COLUMNS, Vec::new(), inner);
        assert_eq!(flag_after_nest(nest), Some(true));
    }

    /// A mutable alias can be rewritten between its declaration and the store.
    #[test]
    fn test_unzeroed_alloc_nest_through_mutable_alias_keeps_calloc() {
        let inner = vec![
            alias_decl(cell_index(COLUMNS), Mutability::Mutable),
            store_arr_idx(0, ALIAS_LOCAL, lit_int(7)),
        ];
        let nest = nest_of(ROWS, COLUMNS, Vec::new(), inner);
        assert_eq!(flag_after_nest(nest), Some(false));
    }

    /// An alias for a different expression is not the cell index.
    #[test]
    fn test_unzeroed_alloc_nest_through_alias_of_another_index_keeps_calloc() {
        let inner = vec![
            alias_decl(cell_index(COLUMNS + 1), Mutability::Immutable),
            store_arr_idx(0, ALIAS_LOCAL, lit_int(7)),
        ];
        let nest = nest_of(ROWS, COLUMNS, Vec::new(), inner);
        assert_eq!(flag_after_nest(nest), Some(false));
    }

    /// The nest covers `ROWS * (COLUMNS - 1)` cells, not the buffer's count.
    #[test]
    fn test_unzeroed_alloc_nest_with_wrong_count_keeps_calloc() {
        let store = store_arr_at(0, cell_index(COLUMNS - 1), lit_int(7));
        let nest = nest_of(ROWS, COLUMNS - 1, Vec::new(), vec![store]);
        assert_eq!(flag_after_nest(nest), Some(false));
    }

    /// A stride other than the inner extent overlaps rows and skips cells.
    #[test]
    fn test_unzeroed_alloc_nest_with_stride_below_extent_keeps_calloc() {
        const SHORT_STRIDE: i128 = 4;
        let store = store_arr_at(0, cell_index(SHORT_STRIDE), lit_int(7));
        let nest = nest_of(ROWS, COLUMNS, Vec::new(), vec![store]);
        assert_eq!(flag_after_nest(nest), Some(false));
    }

    /// A store under a condition may not run on every iteration.
    #[test]
    fn test_unzeroed_alloc_nest_with_conditional_store_keeps_calloc() {
        let store = store_arr_at(0, cell_index(COLUMNS), lit_int(7));
        let nest = nest_of(ROWS, COLUMNS, Vec::new(), vec![if_true(store)]);
        assert_eq!(flag_after_nest(nest), Some(false));
    }

    /// Rewriting the outer induction from the outer body breaks the bijection.
    #[test]
    fn test_unzeroed_alloc_nest_with_mutated_outer_induction_keeps_calloc() {
        let store = store_arr_at(0, cell_index(COLUMNS), lit_int(7));
        let nest = nest_of(ROWS, COLUMNS, vec![incr_idx(ROW_LOCAL)], vec![store]);
        assert_eq!(flag_after_nest(nest), Some(false));
    }

    /// Rewriting the inner induction does the same one level down.
    #[test]
    fn test_unzeroed_alloc_nest_with_mutated_inner_induction_keeps_calloc() {
        let store = store_arr_at(0, cell_index(COLUMNS), lit_int(7));
        let nest = nest_of(
            ROWS,
            COLUMNS,
            Vec::new(),
            vec![store, incr_idx(COLUMN_LOCAL)],
        );
        assert_eq!(flag_after_nest(nest), Some(false));
    }

    /// A `break` in the inner body can skip the rest of a row.
    #[test]
    fn test_unzeroed_alloc_nest_with_break_keeps_calloc() {
        let store = store_arr_at(0, cell_index(COLUMNS), lit_int(7));
        let leave = HirStmt::new(HirStmtKind::Break, sp());
        let nest = nest_of(ROWS, COLUMNS, Vec::new(), vec![store, leave]);
        assert_eq!(flag_after_nest(nest), Some(false));
    }

    /// A second statement of the outer body reading the buffer sees raw cells.
    #[test]
    fn test_unzeroed_alloc_nest_with_outer_read_keeps_calloc() {
        let read = HirStmt::new(HirStmtKind::Expression(index_read_of(0)), sp());
        let store = store_arr_at(0, cell_index(COLUMNS), lit_int(7));
        let nest = nest_of(ROWS, COLUMNS, vec![read], vec![store]);
        assert_eq!(flag_after_nest(nest), Some(false));
    }

    /// An index type too narrow for the cell count wraps, so rows collide.
    #[test]
    fn test_unzeroed_alloc_nest_with_index_too_narrow_keeps_calloc() {
        let store = store_arr_at(0, cell_index_over(COLUMNS, HirType::I8), lit_int(7));
        let nest = nest_of(ROWS, COLUMNS, Vec::new(), vec![store]);
        assert_eq!(flag_after_nest(nest), Some(false));
    }

    /// The stored value must still be read-only: a call outside the quiet set
    /// may raise mid-fill.
    #[test]
    fn test_unzeroed_alloc_nest_store_through_loud_call_keeps_calloc() {
        let store = store_arr_at(0, cell_index(COLUMNS), direct_call_on_index());
        let nest = nest_of(ROWS, COLUMNS, Vec::new(), vec![store]);
        assert_eq!(flag_after_nest(nest), Some(false));
    }

    /// A `new T[A * B]` filled by the nest drops its clearing pass.
    #[test]
    fn test_new_array_nest_full_fill_is_uninitialised() {
        let store = store_arr_at(0, cell_index(COLUMNS), lit_int(7));
        let mut block = HirBlock::new(
            vec![
                decl(0, new_array_of(HirType::I32, lit_int(HEAP_N))),
                nest_of(ROWS, COLUMNS, Vec::new(), vec![store]),
            ],
            sp(),
        );
        scan(&mut block);
        assert_eq!(extract_data_init(&block.stmts[0]), Some(DataInit::Unzeroed));
    }
}
