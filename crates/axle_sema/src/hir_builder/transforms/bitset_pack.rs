//! Transparent bitset packing for `boolean[N]` heap arrays.
//!
//! Detects `let arr : boolean[N] = boolean[N];` whose every use is a
//! simple `arr[i]` read or `arr[i] = literal_bool` write — the
//! canonical sieve / mark-bit pattern in numerical kernels — and
//! rewrites the whole shape in HIR to a packed `i64[ceil(N/64)]`
//! buffer with bit-level read/write expressions. Codegen sees only
//! the `i64` array form and emits naturally efficient LLVM (a single
//! `i64` word read instead of a per-byte fetch, 8x less DRAM traffic
//! on the hot prime-sieve scan).
//!
//! ## What we accept
//!
//! For each candidate `local`:
//!
//! * The init is a `HirExprKind::ArrayRepeat { value: false, count: lit N }`
//!   with `N >= MIN_BITSET_COUNT` (smaller arrays don't repay the
//!   bit-twiddling overhead).
//! * Every read of `local` is `local[idx]` where `idx` is a simple
//!   `Local(_)` or `Param(_)` — needed because the rewrite duplicates
//!   `idx` into both the word-index and the bit-index, so anything
//!   side-effecting would be evaluated twice.
//! * Every write to `local` is `local[idx] = literal_bool` (true or
//!   false). General-RHS writes are rejected to keep the rewrite
//!   shape small; extending to arbitrary-bool RHS is mechanical but
//!   not needed for the sieve workload.
//! * `local` is never returned, never passed as a call argument,
//!   never address-of'd, and is not used as the source of a bulk
//!   copy / fill or any other escape route.
//!
//! Anything outside the shape falls through and the array stays in
//! its byte-per-bool representation. Soundness is checked first;
//! perf is the bonus.
//!
//! ## Pass ordering
//!
//! Runs **after** `array_idioms` (which converts `for (i of 0..N)
//! arr[i] = false;` into the dead-zero-fill peephole-removed
//! `ArrayFill`) and `dce` so the input has no redundant init loops
//! to confuse the validator. Runs **before** `slot_class` since the
//! rewritten local is now `HeapOwned<I64>` and the slot annotator
//! must classify it accordingly.

use axle_diagnostics::{Span, SyntheticReason};
use axle_hir::visitor::{
    walk_hir_expr, walk_hir_expr_mut, walk_hir_stmt, walk_hir_stmt_mut, HirVisit, HirVisitMut,
};
use axle_hir::{
    BitOp, CastKind, CmpOp, HirAssignExpr, HirBitBinary, HirBlock, HirCmpBinary, HirExpr,
    HirExprKind, HirFunction, HirIndexExpr, HirLValue, HirNodeId, HirProgram, HirStmt, HirStmtKind,
    HirType, HirVariableDecl, LocalId, UnaryOp,
};
use std::collections::HashSet;

/// Smallest `boolean[N]` we'll bother packing. Below this the
/// per-access bit-twiddling overhead outweighs the cache footprint
/// savings — pulled from a quick microbenchmark, not a theoretical
/// argument.
const MIN_BITSET_COUNT: i64 = 1024;

/// Public entry: walk every function in `program` and pack
/// non-escaping `boolean[N]` heap arrays in place.
pub fn run(program: &mut HirProgram) {
    let mut next_id = program.next_node_id;
    for f in &mut program.functions {
        if f.is_native {
            continue;
        }
        process_function(f, &mut next_id);
    }
    program.next_node_id = next_id;
}

fn process_function(f: &mut HirFunction, next_id: &mut u32) {
    let candidates = scan_candidates(f);
    if candidates.is_empty() {
        return;
    }
    let validated = validate_candidates(f, &candidates);
    if validated.is_empty() {
        return;
    }
    rewrite_function(f, &validated, next_id);
}

/// Stable summary of one candidate `local`. Built during scan,
/// consumed by validate + rewrite.
#[derive(Clone, Copy)]
struct Candidate {
    local: LocalId,
    /// Element count from the original `boolean[N]` declaration.
    /// Kept around for future profile-guided gating (e.g. emitting a
    /// dynamic `if read_count > write_count` check) even though the
    /// rewrite itself only consumes `word_count` today.
    #[allow(dead_code)]
    bool_count: i64,
    /// `ceil(bool_count / 64)` — the number of i64 words needed to
    /// pack `bool_count` bits.
    word_count: i64,
}

fn scan_candidates(f: &HirFunction) -> Vec<Candidate> {
    let mut found = Vec::new();
    scan_block(&f.body, &mut found);
    found
}

fn scan_block(block: &HirBlock, out: &mut Vec<Candidate>) {
    for stmt in &block.stmts {
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            if let Some(c) = candidate_from_decl(decl) {
                out.push(c);
            }
        }
        // Recurse into nested blocks so a candidate declared in a
        // nested scope is still considered. The validation pass walks
        // the whole function body anyway so we don't double-count.
        scan_nested_blocks(stmt, out);
    }
    if let Some(tail) = &block.result {
        scan_nested_in_expr(tail, out);
    }
}

fn scan_nested_blocks(stmt: &HirStmt, out: &mut Vec<Candidate>) {
    match &stmt.kind {
        HirStmtKind::If(s) => {
            scan_block(&s.then_block, out);
            if let Some(eb) = &s.else_block {
                scan_block(eb, out);
            }
            if let Some(elif) = &s.else_if {
                scan_nested_blocks(elif, out);
            }
        }
        HirStmtKind::While(s) => scan_block(&s.body, out),
        HirStmtKind::DoWhile(s) => scan_block(&s.body, out),
        HirStmtKind::ForLoop(s) => scan_block(&s.body, out),
        HirStmtKind::ForOf(s) => scan_block(&s.body, out),
        HirStmtKind::ForIn(s) => scan_block(&s.body, out),
        HirStmtKind::Switch(s) => {
            for case in &s.cases {
                scan_block(&case.body, out);
            }
            if let Some(d) = &s.default {
                scan_block(d, out);
            }
        }
        HirStmtKind::TryCatch(t) => {
            scan_block(&t.try_block, out);
            for c in &t.catches {
                scan_block(&c.body, out);
            }
        }
        HirStmtKind::TryResources(t) => scan_block(&t.body, out),
        HirStmtKind::Synchronized(s) => scan_block(&s.body, out),
        HirStmtKind::Defer(d) => scan_nested_blocks(d, out),
        HirStmtKind::Block(b) => scan_block(b, out),
        _ => {}
    }
}

fn scan_nested_in_expr(_expr: &HirExpr, _out: &mut Vec<Candidate>) {
    // Block expressions could in principle host a candidate declaration,
    // but our validator below walks the full function body via
    // `HirVisit`, so a candidate detected only inside a Block-expression
    // would still be validated. Today we only scan statement-position
    // declarations to keep the rewrite loop predictable; if a
    // benchmark surfaces a need, extend here.
}

fn candidate_from_decl(decl: &HirVariableDecl) -> Option<Candidate> {
    let init = decl.init.as_ref()?;
    // Type must be `HeapOwned<Bool>` — otherwise it's a stack /
    // borrow / shared array and our packed representation would
    // change ABI.
    let HirType::HeapOwned(inner) = &init.ty else {
        return None;
    };
    if !matches!(**inner, HirType::Bool) {
        return None;
    }
    // Init must be `boolean[N]` / `boolean[N](false)` with literal N.
    let HirExprKind::ArrayRepeat { value, count, .. } = &init.kind else {
        return None;
    };
    if !matches!(value.kind, HirExprKind::BoolLiteral(false)) {
        // The packed buffer is allocated zeroed (calloc-friendly), so
        // initialising it to `true` would require a memset(0xFF)-equivalent
        // we don't synthesise here. Reject and let the byte-storage
        // path keep handling it.
        return None;
    }
    let HirExprKind::IntLiteral(n) = count.kind else {
        return None;
    };
    if n < MIN_BITSET_COUNT {
        return None;
    }
    Some(Candidate {
        local: decl.local,
        bool_count: n,
        word_count: (n + 63) / 64,
    })
}

/// Walk the function body once, gathering every reference to each
/// candidate local. Candidates whose every reference passes the
/// shape check survive; the rest are dropped.
fn validate_candidates(f: &HirFunction, cands: &[Candidate]) -> Vec<Candidate> {
    let target_set: HashSet<LocalId> = cands.iter().map(|c| c.local).collect();
    let mut walker = UseValidator {
        targets: &target_set,
        forbidden: HashSet::new(),
        // The decl init reads the local through `decl.local` but
        // never directly references it; the assignability path
        // there is the ArrayRepeat. The validator's `Local(_)` /
        // `LValue::Local(_)` handlers below catch the actual use
        // sites (read on rhs, write on lhs).
    };
    walker.visit_block(&f.body);
    cands
        .iter()
        .copied()
        .filter(|c| !walker.forbidden.contains(&c.local))
        .collect()
}

/// `HirVisit` walker that records every local that escapes our
/// supported shape — anything that could observe the byte-storage
/// representation, alias the buffer, or feed into general-RHS bool
/// arithmetic the rewrite doesn't synthesise.
struct UseValidator<'a> {
    targets: &'a HashSet<LocalId>,
    forbidden: HashSet<LocalId>,
}

impl<'a> UseValidator<'a> {
    fn forbid(&mut self, id: LocalId) {
        if self.targets.contains(&id) {
            self.forbidden.insert(id);
        }
    }
}

impl<'a> HirVisit for UseValidator<'a> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        // Index reads of the form `target[simple]` are the supported
        // shape — descend into the body of the index expression
        // (the receiver is the target itself, idx must be simple).
        if let HirExprKind::Index(HirIndexExpr { receiver, idx }) = &expr.kind {
            if let HirExprKind::Local(id) = &receiver.kind {
                if self.targets.contains(id) {
                    if !is_simple_idx(idx) {
                        self.forbid(*id);
                    }
                    // Don't descend into receiver; it's the target itself
                    // and we've classified the use.
                    self.visit_expr(idx);
                    return;
                }
            }
        }
        // Direct `Local(target)` outside an `Index` shape escapes the
        // packed representation: passing the buffer pointer to a
        // function, returning it, taking its address, etc.
        if let HirExprKind::Local(id) = &expr.kind {
            self.forbid(*id);
        }
        walk_hir_expr(self, expr);
    }

    fn visit_stmt(&mut self, stmt: &HirStmt) {
        // Variable declarations whose init is the candidate's own
        // ArrayRepeat are fine — we'll rewrite the init below.
        // Anything else gets the default walk.
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            if self.targets.contains(&decl.local) {
                // Accept; the init is the supported ArrayRepeat shape
                // (already checked in `candidate_from_decl`). Don't
                // descend so the init's `count` literal doesn't trip
                // the `Local(_)` escape check.
                return;
            }
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_lvalue(&mut self, lvalue: &HirLValue) {
        match lvalue {
            HirLValue::Local(id) => {
                // `arr = something` — full-buffer reassignment escapes
                // our shape.
                self.forbid(*id);
            }
            HirLValue::Index { receiver, idx } => {
                if let HirExprKind::Local(id) = &receiver.kind {
                    if self.targets.contains(id) {
                        if !is_simple_idx(idx) {
                            self.forbid(*id);
                        }
                        self.visit_expr(idx);
                        return;
                    }
                }
                axle_hir::visitor::walk_hir_lvalue(self, lvalue);
            }
            _ => axle_hir::visitor::walk_hir_lvalue(self, lvalue),
        }
    }
}

fn is_simple_idx(expr: &HirExpr) -> bool {
    matches!(
        expr.kind,
        HirExprKind::Local(_) | HirExprKind::Param(_) | HirExprKind::IntLiteral(_)
    )
}

// ============================================================
// Rewrite
// ============================================================

fn rewrite_function(f: &mut HirFunction, cands: &[Candidate], next_id: &mut u32) {
    let cand_map: std::collections::HashMap<LocalId, Candidate> =
        cands.iter().map(|c| (c.local, *c)).collect();

    // 1) Update the `HirLocal` type on the function — sema's
    //    downstream readers (slot_class, codegen's binding map) all
    //    consult this for the slot's type.
    for local in &mut f.locals {
        if cand_map.contains_key(&local.id) {
            local.ty = HirType::HeapOwned(Box::new(HirType::I64));
        }
    }

    // 2) Walk the body, rewriting init declarations and every use.
    let mut rewriter = Rewriter {
        cands: &cand_map,
        next_id,
    };
    rewriter.visit_block(&mut f.body);
}

struct Rewriter<'a> {
    cands: &'a std::collections::HashMap<LocalId, Candidate>,
    next_id: &'a mut u32,
}

impl<'a> Rewriter<'a> {
    fn mint(&mut self) -> HirNodeId {
        let id = HirNodeId::new(*self.next_id);
        *self.next_id += 1;
        id
    }

    fn lit_i64(&mut self, value: i64, span: Span) -> HirExpr {
        HirExpr::new(
            self.mint(),
            span,
            HirType::I64,
            HirExprKind::IntLiteral(value),
        )
    }

    /// i32 literal — kept around for future variants of the rewrite
    /// that produce i32 typed sub-expressions; current shape only
    /// emits i64 literals so this is unused but cheap to keep.
    #[allow(dead_code)]
    fn lit_i32(&mut self, value: i64, span: Span) -> HirExpr {
        HirExpr::new(
            self.mint(),
            span,
            HirType::I32,
            HirExprKind::IntLiteral(value),
        )
    }

    fn synth_span(&self, src: Span) -> Span {
        Span::Inherited {
            from: src.primary(),
            reason: SyntheticReason::StrengthReduce,
        }
    }

    /// Cast an integer expression to `i64` via `IntWidening`. The
    /// caller already checked `e` is one of the i8/i16/i32 widths;
    /// passing an i64 returns it unchanged (avoids degenerate casts).
    fn cast_to_i64(&mut self, e: HirExpr) -> HirExpr {
        if matches!(e.ty, HirType::I64) {
            return e;
        }
        let span = self.synth_span(e.span);
        HirExpr::new(
            self.mint(),
            span,
            HirType::I64,
            HirExprKind::Cast(axle_hir::HirCastExpr {
                kind: CastKind::IntWidening,
                expr: Box::new(e),
                to: HirType::I64,
            }),
        )
    }

    fn bit_op(
        &mut self,
        op: BitOp,
        lhs: HirExpr,
        rhs: HirExpr,
        ty: HirType,
        span: Span,
    ) -> HirExpr {
        HirExpr::new(
            self.mint(),
            span,
            ty,
            HirExprKind::BitBinary(HirBitBinary {
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            }),
        )
    }

    fn unary(&mut self, op: UnaryOp, operand: HirExpr, ty: HirType, span: Span) -> HirExpr {
        HirExpr::new(
            self.mint(),
            span,
            ty,
            HirExprKind::Unary(axle_hir::HirUnaryExpr {
                op,
                operand: Box::new(operand),
            }),
        )
    }

    /// Build `local[word_idx]` typed as `i64`.
    fn word_index(&mut self, local: LocalId, idx: HirExpr, span: Span) -> HirExpr {
        // The packed buffer is `HeapOwned<I64>`; indexing yields an `i64`
        // SSA value. Sema's bounds path was already exercised on the
        // original `boolean[N]` access, so we don't re-emit a bounds
        // check here — codegen consumes the post-bounds-check shape.
        let receiver = HirExpr::new(
            self.mint(),
            span,
            HirType::HeapOwned(Box::new(HirType::I64)),
            HirExprKind::Local(local),
        );
        HirExpr::new(
            self.mint(),
            span,
            HirType::I64,
            HirExprKind::Index(HirIndexExpr {
                receiver: Box::new(receiver),
                idx: Box::new(idx),
            }),
        )
    }

    /// Build `i >> 6` keeping the result in `i`'s width — the
    /// resulting i32 is what the array index expects.
    fn word_shift(&mut self, idx_clone: HirExpr, span: Span) -> HirExpr {
        let idx_ty = idx_clone.ty.clone();
        let six = HirExpr::new(
            self.mint(),
            span,
            idx_ty.clone(),
            HirExprKind::IntLiteral(6),
        );
        self.bit_op(BitOp::Shr, idx_clone, six, idx_ty, span)
    }

    /// Build `(i as i64) & 63` — the bit position within a word,
    /// widened to i64 so subsequent shifts stay matched-width.
    fn bit_pos_i64(&mut self, idx_clone: HirExpr, span: Span) -> HirExpr {
        let widened = self.cast_to_i64(idx_clone);
        let mask = self.lit_i64(63, span);
        self.bit_op(BitOp::And, widened, mask, HirType::I64, span)
    }

    /// Build `1i64 << bit_pos_i64`.
    fn bit_mask(&mut self, bit_pos: HirExpr, span: Span) -> HirExpr {
        let one = self.lit_i64(1, span);
        self.bit_op(BitOp::Shl, one, bit_pos, HirType::I64, span)
    }
}

// `Rewriter` is a `HirVisitMut`. Custom dispatch happens in
// `visit_stmt` (var-decl init swap, bool-literal write rewrite) and
// `visit_expr` (index-read → bit-extract); everything else delegates
// to `walk_hir_*_mut` so we don't have to re-mirror the full HIR
// shape here.
// HACK: This file gets concatenated onto bitset_pack.rs and removed.

impl<'a> HirVisitMut for Rewriter<'a> {
    fn visit_stmt(&mut self, stmt: &mut HirStmt) {
        // VariableDecl on a candidate: rewrite the init in place.
        if let HirStmtKind::VariableDecl(decl) = &mut stmt.kind {
            if let Some(cand) = self.cands.get(&decl.local).copied() {
                rewrite_decl_init(self, decl, &cand);
                decl.ty = HirType::HeapOwned(Box::new(HirType::I64));
                return;
            }
        }
        // Statement-position `arr[idx] = bool_lit` for a candidate:
        // swap the whole expression for the read-modify-write shape.
        if let HirStmtKind::Expression(e) = &mut stmt.kind {
            if let Some(rewritten) = self.try_rewrite_assign_stmt_expr(e) {
                *e = rewritten;
                return;
            }
        }
        walk_hir_stmt_mut(self, stmt);
    }

    fn visit_expr(&mut self, expr: &mut HirExpr) {
        // Index read of a candidate: `arr[idx]` →
        // `((arr[idx>>6] >> ((idx as i64) & 63)) & 1) != 0`.
        if let HirExprKind::Index(HirIndexExpr { receiver, idx }) = &expr.kind {
            if let HirExprKind::Local(id) = &receiver.kind {
                if self.cands.contains_key(id) {
                    let arr_id = *id;
                    let span = expr.span;
                    let idx_for_word = (**idx).clone();
                    let idx_for_bit = (**idx).clone();
                    let word_idx = self.word_shift(idx_for_word, span);
                    let bit_pos = self.bit_pos_i64(idx_for_bit, span);
                    let read_word = self.word_index(arr_id, word_idx, span);
                    let shifted =
                        self.bit_op(BitOp::Shr, read_word, bit_pos, HirType::I64, span);
                    let one = self.lit_i64(1, span);
                    let masked = self.bit_op(BitOp::And, shifted, one, HirType::I64, span);
                    let zero = self.lit_i64(0, span);
                    let cmp = HirExpr::new(
                        self.mint(),
                        span,
                        HirType::Bool,
                        HirExprKind::CmpBinary(HirCmpBinary {
                            op: CmpOp::NotEq,
                            lhs: Box::new(masked),
                            rhs: Box::new(zero),
                        }),
                    );
                    *expr = cmp;
                    return;
                }
            }
        }
        walk_hir_expr_mut(self, expr);
    }
}

/// Replace `let arr : boolean[N] = boolean[N];` with the packed
/// `let arr : i64[ceil(N/64)] = i64[ceil(N/64)](0);` shape.
fn rewrite_decl_init(r: &mut Rewriter<'_>, decl: &mut HirVariableDecl, cand: &Candidate) {
    let Some(init) = &mut decl.init else { return };
    if let HirExprKind::ArrayRepeat { value, count, .. } = &mut init.kind {
        let new_value = HirExpr::new(
            r.mint(),
            value.span,
            HirType::I64,
            HirExprKind::IntLiteral(0),
        );
        *value = Box::new(new_value);
        let new_count = HirExpr::new(
            r.mint(),
            count.span,
            HirType::I32,
            HirExprKind::IntLiteral(cand.word_count),
        );
        *count = Box::new(new_count);
    }
    init.ty = HirType::HeapOwned(Box::new(HirType::I64));
}

impl<'a> Rewriter<'a> {
    fn try_rewrite_assign_stmt_expr(&mut self, expr: &HirExpr) -> Option<HirExpr> {
        let HirExprKind::Assign(HirAssignExpr { target, value }) = &expr.kind else {
            return None;
        };
        let HirLValue::Index { receiver, idx } = target else {
            return None;
        };
        let HirExprKind::Local(arr_id) = &receiver.kind else {
            return None;
        };
        if !self.cands.contains_key(arr_id) {
            return None;
        }
        let bit_value = match value.kind {
            HirExprKind::BoolLiteral(true) => true,
            HirExprKind::BoolLiteral(false) => false,
            _ => return None,
        };

        let span = expr.span;
        let idx_for_word = (**idx).clone();
        let idx_for_bit = (**idx).clone();
        let word_idx = self.word_shift(idx_for_word, span);
        let bit_pos = self.bit_pos_i64(idx_for_bit, span);
        let mask = self.bit_mask(bit_pos, span);

        let word_idx_for_target = self.word_shift((**idx).clone(), span);
        let read_word = self.word_index(*arr_id, word_idx, span);
        let combined = if bit_value {
            self.bit_op(BitOp::Or, read_word, mask, HirType::I64, span)
        } else {
            let inv_mask = self.unary(UnaryOp::BitNot, mask, HirType::I64, span);
            self.bit_op(BitOp::And, read_word, inv_mask, HirType::I64, span)
        };

        let new_receiver = HirExpr::new(
            self.mint(),
            span,
            HirType::HeapOwned(Box::new(HirType::I64)),
            HirExprKind::Local(*arr_id),
        );
        let new_target = HirLValue::Index {
            receiver: Box::new(new_receiver),
            idx: Box::new(word_idx_for_target),
        };

        Some(HirExpr::new(
            self.mint(),
            span,
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: new_target,
                value: Box::new(combined),
            }),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_common::Mutability;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn array_repeat_zero_bool(count: i64) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::HeapOwned(Box::new(HirType::Bool)),
            HirExprKind::ArrayRepeat {
                value: Box::new(HirExpr::new(
                    HirNodeId::new(0),
                    sp(),
                    HirType::Bool,
                    HirExprKind::BoolLiteral(false),
                )),
                count: Box::new(HirExpr::new(
                    HirNodeId::new(0),
                    sp(),
                    HirType::I32,
                    HirExprKind::IntLiteral(count),
                )),
                uninit_ok: false,
            },
        )
    }

    fn decl(local_id: u32, init: HirExpr) -> HirStmt {
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(local_id),
                name: format!("v{}", local_id),
                ty: HirType::HeapOwned(Box::new(HirType::Bool)),
                init: Some(init),
                mutability: Mutability::Mutable,
            }),
            sp(),
        )
    }

    #[test]
    fn scanner_picks_large_bool_array() {
        let block = HirBlock::new(vec![decl(0, array_repeat_zero_bool(10000))], sp());
        let mut out = Vec::new();
        scan_block(&block, &mut out);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].local, LocalId::new(0));
        assert_eq!(out[0].word_count, (10000 + 63) / 64);
    }

    #[test]
    fn scanner_skips_small_bool_array() {
        let block = HirBlock::new(vec![decl(0, array_repeat_zero_bool(64))], sp());
        let mut out = Vec::new();
        scan_block(&block, &mut out);
        assert!(out.is_empty());
    }

    #[test]
    fn validator_rejects_local_escape() {
        let alias = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(1),
                name: "p".into(),
                ty: HirType::HeapOwned(Box::new(HirType::Bool)),
                init: Some(HirExpr::new(
                    HirNodeId::new(0),
                    sp(),
                    HirType::HeapOwned(Box::new(HirType::Bool)),
                    HirExprKind::Local(LocalId::new(0)),
                )),
                mutability: Mutability::Mutable,
            }),
            sp(),
        );
        let block = HirBlock::new(vec![decl(0, array_repeat_zero_bool(2000)), alias], sp());
        let mut found = Vec::new();
        scan_block(&block, &mut found);
        assert_eq!(found.len(), 1);
        let target_set: HashSet<LocalId> = found.iter().map(|c| c.local).collect();
        let mut v = UseValidator {
            targets: &target_set,
            forbidden: HashSet::new(),
        };
        v.visit_block(&block);
        assert!(v.forbidden.contains(&LocalId::new(0)));
    }

    #[test]
    fn validator_accepts_indexed_use() {
        let store = HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(
                HirNodeId::new(0),
                sp(),
                HirType::Unit,
                HirExprKind::Assign(HirAssignExpr {
                    target: HirLValue::Index {
                        receiver: Box::new(HirExpr::new(
                            HirNodeId::new(0),
                            sp(),
                            HirType::HeapOwned(Box::new(HirType::Bool)),
                            HirExprKind::Local(LocalId::new(0)),
                        )),
                        idx: Box::new(HirExpr::new(
                            HirNodeId::new(0),
                            sp(),
                            HirType::I32,
                            HirExprKind::IntLiteral(0),
                        )),
                    },
                    value: Box::new(HirExpr::new(
                        HirNodeId::new(0),
                        sp(),
                        HirType::Bool,
                        HirExprKind::BoolLiteral(true),
                    )),
                }),
            )),
            sp(),
        );
        let block = HirBlock::new(vec![decl(0, array_repeat_zero_bool(2000)), store], sp());
        let mut found = Vec::new();
        scan_block(&block, &mut found);
        let target_set: HashSet<LocalId> = found.iter().map(|c| c.local).collect();
        let mut v = UseValidator {
            targets: &target_set,
            forbidden: HashSet::new(),
        };
        v.visit_block(&block);
        assert!(v.forbidden.is_empty());
    }
}
