//! Statement-level idiom recognition: rewrite `for i of lo..hi`
//! loops whose body is a single `arr[i] = byte_const` or
//! `dst[i] = src[i]` into `HirStmtKind::ArrayFill` /
//! `HirStmtKind::ArrayCopy`. Codegen lowers the new variants to
//! `@llvm.memset` / `@llvm.memcpy` directly.
//!
//! The matcher is a pure HIR walk and lives in sema rather than in
//! codegen so codegen stays a strict transcriber — it never inspects
//! loop body shape, it just lowers whichever variant sema produced.
//!
//! ## Interaction with `uninit_alloc`
//!
//! This pass runs in `run_pre_check`; `uninit_alloc` runs later in
//! `run_post_check`, and flips a zero-`ArrayRepeat` decl's `uninit_ok`
//! (skipping the calloc zero-fill) when it recognises a following
//! `for (i of 0..N) { dst[i] = … }` that writes every element. Once this
//! pass has canonicalised a fill loop into an `ArrayFill`, that statement
//! is no longer a `ForOf` and `uninit_alloc` cannot see it — so this pass
//! flips `uninit_ok` itself, in the same step, whenever the `ArrayFill` it
//! just emitted covers the whole buffer with a non-zero byte
//! ([`calloc_elision`]). Otherwise `let a = T[N]; for i { a[i] =
//! nonzero }` would `memset(0)` the buffer (the calloc) and then `memset`
//! it again — one wasted traversal.
//!
//! The two post-passes are complementary and never overlap: a **zero**
//! fill over a calloc is the dead write, and the `ArrayFill` is dropped; a
//! **non-zero** exhaustive fill is the live write, and the calloc is
//! dropped instead. `tests/samples/compile_pass/arrays/`
//! `s08_zero_alloc_then_full_fill.axle` locks the correctness of the
//! result either way.
//!
//! Soundness gates (mirrored from the retired codegen-side matcher):
//!
//!   * The body is exactly one `Expression(Assign(...))` statement
//!     (no tail expression, no other statements).
//!   * The lvalue is `arr[i]` where `i` is the induction local.
//!   * The receiver type is pointer-like (`peel_indexable` succeeds),
//!     so it lowers to a single SSA buffer pointer at codegen time.
//!   * For fill: the RHS literal's storage bytes must all be the same
//!     (byte-replicable). The check here mirrors codegen's
//!     `try_extract_byte_from_hir`; codegen still re-asserts on the
//!     emit path as a defensive guard.
//!   * For copy: the RHS is `Index(other, i)` over a pointer-like
//!     receiver of the same element type, AND sema can prove `dst`
//!     and `src` denote **distinct, non-aliasing buffers** (each a
//!     bare local rooted at a different fresh allocation, neither
//!     reassigned — see [`alias`]). `@llvm.memcpy` is undefined
//!     behaviour on overlapping operands, and an array value is a
//!     pointer — so `let b = a; for i { b[i] = a[i] }` would memcpy a
//!     buffer onto itself. When distinctness is not provable the loop
//!     is left as a plain element copy (always correct). The
//!     same-SSA-buffer `arr[i] = arr[i]` case is additionally caught
//!     at codegen.

mod alias;
mod calloc_elision;
mod for_loop;

use alias::{peel_local, AliasMap};

use axle_common::limits::MEMCPY_INLINE_MAX_BYTES;
use axle_diagnostics::Span;
use axle_hir::visitor::{walk_hir_block_mut, walk_hir_expr, HirVisit, HirVisitMut};
use axle_hir::{
    ArrayBulkMode, FillByte, HirArrayCopyStmt, HirArrayFillStmt, HirAssignExpr, HirBlock, HirExpr,
    HirExprKind, HirForOfStmt, HirForPattern, HirLValue, HirProgram, HirRangeBinary, HirStmt,
    HirStmtKind, HirType, LiteralRef, LocalId, PlaceRef,
};

pub(super) fn run(program: &mut HirProgram) {
    // Per-body alias map: aliasing is a body-local property, so a
    // fresh `AliasMap` is built for each function and each top-level
    // lambda before its block is rewritten.
    for f in &mut program.functions {
        let mut p = ArrayIdioms {
            aliases: AliasMap::build(&f.body),
        };
        p.visit_block(&mut f.body);
    }
    for lambda in &mut program.lambdas {
        let mut p = ArrayIdioms {
            aliases: AliasMap::build(&lambda.body),
        };
        p.visit_block(&mut lambda.body);
    }
}

struct ArrayIdioms {
    aliases: AliasMap,
}

impl HirVisitMut for ArrayIdioms {
    fn visit_block(&mut self, block: &mut HirBlock) {
        // Bottom-up: rewrite inner blocks first. The outer loop's
        // body is rewritten *before* we examine its parent — so a
        // nested matchable idiom collapses to ArrayFill / ArrayCopy
        // and the outer for-of (if any) sees the rewritten form.
        walk_hir_block_mut(self, block);
        for i in 0..block.stmts.len() {
            // Both loop forms normalise to the same `(LocalId,
            // HirRangeBinary)` couple before the shared body matcher runs,
            // so a C-style `for (i = lo; i < hi; i++)` fills / copies the
            // same way its `for i of lo..hi` twin does.
            let rewritten = try_rewrite_for_of(&block.stmts[i], &self.aliases)
                .or_else(|| for_loop::try_rewrite_for_loop(&block.stmts[i], &self.aliases));
            if let Some(rewritten) = rewritten {
                block.stmts[i] = rewritten;
            }
        }
        // Reconcile each freshly-emitted `ArrayFill` with the allocation
        // right before it: one of the two writes is always redundant.
        calloc_elision::reconcile(block);
    }
}

/// Returns `Some(stmt)` when `stmt` is a `for i of lo..hi { … }`
/// whose body matches the fill or copy shape; the returned stmt is
/// the corresponding `ArrayFill` / `ArrayCopy`. The copy shape is
/// additionally gated on a no-overlap proof via `aliases` —
/// `@llvm.memcpy` is UB when `dst` and `src` overlap.
fn try_rewrite_for_of(stmt: &HirStmt, aliases: &AliasMap) -> Option<HirStmt> {
    let HirStmtKind::ForOf(HirForOfStmt {
        pattern,
        iterable,
        body,
        ..
    }) = &stmt.kind
    else {
        return None;
    };
    let induction = match pattern {
        HirForPattern::Identifier(id) => *id,
        // Destructuring patterns over a range are rejected by codegen;
        // they certainly don't match a single `arr[i] = …` body either.
        HirForPattern::Destructure(_) => return None,
    };
    let range = match &iterable.kind {
        HirExprKind::RangeBinary(r) => r,
        _ => return None,
    };
    recognise_fill_or_copy(induction, range, body, stmt.span, aliases)
}

/// The shared body matcher both loop forms feed once they have
/// normalised to the same `(induction, range)` couple. Recognises a
/// single `arr[i] = <fill>` or `dst[i] = src[i]` body and returns the
/// corresponding `ArrayFill` / `ArrayCopy`, or `None` when the body is
/// any other shape.
///
/// `range` is the (hoistable, unit-ascending) loop range — the for-of
/// iterable's `RangeBinary`, or the C-style header lowered to one by
/// [`for_loop`]. `span` is the loop statement's span, carried onto the
/// synthesised stmt.
pub(in crate::hir_passes::array_idioms) fn recognise_fill_or_copy(
    induction: LocalId,
    range: &HirRangeBinary,
    body: &HirBlock,
    span: Span,
    aliases: &AliasMap,
) -> Option<HirStmt> {
    let assign = single_index_assign(body)?;
    let (receiver, idx) = match &assign.target {
        HirLValue::Index { receiver, idx, .. } => (receiver.as_ref(), idx.as_ref()),
        _ => return None,
    };
    if !is_local_with_id(idx, induction) {
        return None;
    }
    if !receiver.ty.is_pointer_like() {
        return None;
    }
    let elem_ty = receiver.ty.peel_indexable()?.clone();

    // Constant-byte memset fast path.
    if let Some(byte) = axle_hir::array_fill::extract_fill_byte(&assign.value, &elem_ty) {
        return Some(make_array_fill(
            receiver,
            elem_ty,
            range,
            &assign.value,
            FillByte::Const(byte),
            span,
        ));
    }

    // Runtime single-byte memset path: a non-constant but loop-invariant
    // value over a one-byte element (`i8` / `bool`). Codegen feeds the
    // value (evaluated once) as the runtime `i8` memset operand.
    if runtime_fill_admissible(&assign.value, &elem_ty, induction) {
        return Some(make_array_fill(
            receiver,
            elem_ty,
            range,
            &assign.value,
            FillByte::Runtime((*assign.value).clone()),
            span,
        ));
    }

    if let Some(src_recv) = assign
        .value
        .as_place()
        .and_then(|p| matching_index_load(p, induction))
    {
        if !src_recv.ty.is_pointer_like() {
            return None;
        }
        if !same_element_type(&receiver.ty, &src_recv.ty) {
            return None;
        }
        // `@llvm.memcpy` is UB on overlapping operands. An array value
        // is a pointer, so `dst` and `src` aliasing the same buffer
        // (`let b = a; for i { b[i] = a[i] }`) would memcpy a buffer
        // onto itself. Only rewrite when both receivers are bare
        // locals proven to root at distinct fresh allocations; any
        // other shape (a field, a parameter, an unproven local) keeps
        // the safe element-wise loop.
        if !receivers_provably_distinct(receiver, src_recv, aliases) {
            return None;
        }
        let lower_mode = pick_bulk_mode(range, &elem_ty);
        return Some(HirStmt::new(
            HirStmtKind::ArrayCopy(HirArrayCopyStmt {
                dst: receiver.clone(),
                src: src_recv.clone(),
                elem_ty,
                range: clone_range(range),
                lower_mode,
            }),
            span,
        ));
    }

    None
}

/// Assemble an `ArrayFill` stmt from the matched pieces. `value` keeps
/// the original assignment RHS (so the HIR walkers descend into it);
/// `fill_byte` is the settled memset-byte source codegen reads.
fn make_array_fill(
    receiver: &HirExpr,
    elem_ty: HirType,
    range: &HirRangeBinary,
    value: &HirExpr,
    fill_byte: FillByte,
    span: Span,
) -> HirStmt {
    HirStmt::new(
        HirStmtKind::ArrayFill(HirArrayFillStmt {
            dst: receiver.clone(),
            elem_ty,
            range: clone_range(range),
            value: value.clone(),
            fill_byte,
        }),
        span,
    )
}

/// A runtime (non-constant) fill byte is admissible only when
/// `@llvm.memset` can carry it in a single call: the element must be
/// one byte wide (`storage_byte_size == 1`, i.e. `i8` / `bool`) and the
/// value must be loop-invariant, so evaluating it once before the memset
/// preserves the loop's semantics.
///
/// The value is required to be a *pure arithmetic leaf* — a tree of
/// locals / params / literals / arithmetic (no memory load, call, or
/// allocation). That rules out per-iteration variation and side effects
/// in one predicate, and keeps the byte a self-contained scalar codegen
/// lowers directly (no field / index load whose analysis stamps would
/// have to travel onto the codegen-only `FillByte::Runtime` copy).
/// Reading the induction variable is the one remaining way a pure leaf
/// could vary, so it is excluded explicitly.
fn runtime_fill_admissible(value: &HirExpr, elem_ty: &HirType, induction: LocalId) -> bool {
    axle_hir::array_fill::storage_byte_size(elem_ty) == Some(1)
        && value.is_pure_arith_leaf()
        && !references_local(value, induction)
}

/// `true` when `expr` reads `target` anywhere in its subtree. Rides
/// `HirVisit` so every variant is covered without re-rolling the descent.
pub(super) fn references_local(expr: &HirExpr, target: LocalId) -> bool {
    struct Finder {
        target: LocalId,
        found: bool,
    }
    impl HirVisit for Finder {
        fn visit_expr(&mut self, e: &HirExpr) {
            if self.found {
                return;
            }
            if matches!(&e.kind, HirExprKind::Local(id) if *id == self.target) {
                self.found = true;
                return;
            }
            walk_hir_expr(self, e);
        }
    }
    let mut f = Finder {
        target,
        found: false,
    };
    f.visit_expr(expr);
    f.found
}

/// `true` when the `dst` and `src` array receivers are provably
/// distinct buffers. Conservative: both must be bare local reads
/// (`Cast`/rebind peeled) whose `AliasMap` roots are different fresh
/// allocations. A non-local receiver, an unknown origin, or a shared
/// root all return `false` (assume overlap, keep the loop).
fn receivers_provably_distinct(dst: &HirExpr, src: &HirExpr, aliases: &AliasMap) -> bool {
    let (Some(d), Some(s)) = (peel_local(dst), peel_local(src)) else {
        return false;
    };
    aliases.provably_distinct(d.0, s.0)
}

fn single_index_assign(body: &HirBlock) -> Option<&HirAssignExpr> {
    if body.stmts.len() != 1 || body.result.is_some() {
        return None;
    }
    let stmt = &body.stmts[0];
    let expr = match &stmt.kind {
        HirStmtKind::Expression(e) => e,
        _ => return None,
    };
    match &expr.kind {
        HirExprKind::Assign(a) => Some(a),
        _ => None,
    }
}

fn is_local_with_id(expr: &HirExpr, target: LocalId) -> bool {
    matches!(&expr.kind, HirExprKind::Local(id) if *id == target)
}

fn matching_index_load<'a>(place: PlaceRef<'a>, induction: LocalId) -> Option<&'a HirExpr> {
    match place {
        PlaceRef::Index(i) if is_local_with_id(&i.idx, induction) => Some(i.receiver.as_ref()),
        PlaceRef::Local(_)
        | PlaceRef::Param(_)
        | PlaceRef::Global(_)
        | PlaceRef::Field(_)
        | PlaceRef::SafeField(_)
        | PlaceRef::Index(_)
        | PlaceRef::ScopedPath { .. }
        | PlaceRef::SelfExpr
        | PlaceRef::TupleAccess { .. } => None,
    }
}

fn same_element_type(a: &HirType, b: &HirType) -> bool {
    let Some(ea) = a.peel_indexable() else {
        return false;
    };
    let Some(eb) = b.peel_indexable() else {
        return false;
    };
    ea == eb
}

fn clone_range(r: &HirRangeBinary) -> HirRangeBinary {
    HirRangeBinary {
        inclusive: r.inclusive,
        lo: r.lo.clone(),
        hi: r.hi.clone(),
        signedness: r.signedness,
    }
}

/// Pick the `ArrayBulkMode` codegen will emit for an `ArrayCopy`.
/// Returns `Inline { bytes }` when sema can prove a static byte
/// count of `1..=MEMCPY_INLINE_MAX_BYTES` ; the codegen path then
/// routes through `@llvm.memcpy.inline`. Falls back to
/// `RuntimeIntrinsic` for dynamic bounds, zero-byte ranges, oversized
/// counts, and non-primitive elements whose storage size sema can't
/// fold here.
fn pick_bulk_mode(range: &HirRangeBinary, elem_ty: &HirType) -> ArrayBulkMode {
    let lo = range.lo.as_literal().and_then(const_int);
    let hi = range.hi.as_literal().and_then(const_int);
    let (Some(lo), Some(hi)) = (lo, hi) else {
        return ArrayBulkMode::RuntimeIntrinsic;
    };
    // `checked_sub` guards against an `(lo=-1, hi=i64::MAX)` pairing
    // that overflows i64 in debug builds. Idiomatic Axle ranges are
    // non-negative and small, but `HirRangeBinary` is permissive
    // enough at construction that the i64 subtraction could trip
    // without this guard.
    let Some(raw_diff) = hi.checked_sub(lo) else {
        return ArrayBulkMode::RuntimeIntrinsic;
    };
    if raw_diff < 0 {
        return ArrayBulkMode::RuntimeIntrinsic;
    }
    let raw_count = raw_diff as u64;
    let count = if range.inclusive {
        raw_count.saturating_add(1)
    } else {
        raw_count
    };
    let Some(elem_bytes) = axle_hir::array_fill::storage_byte_size(elem_ty) else {
        return ArrayBulkMode::RuntimeIntrinsic;
    };
    let Some(total) = (elem_bytes as u64).checked_mul(count) else {
        return ArrayBulkMode::RuntimeIntrinsic;
    };
    if total == 0 || total > MEMCPY_INLINE_MAX_BYTES {
        return ArrayBulkMode::RuntimeIntrinsic;
    }
    ArrayBulkMode::Inline {
        bytes: total as u32,
    }
}

fn const_int(lit: LiteralRef) -> Option<i64> {
    match lit {
        LiteralRef::Int(n) => Some(n),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_common::Mutability;
    use axle_diagnostics::Span;
    use axle_hir::{
        HirAllocStrategy, HirNodeId, HirVariableDecl, IndexSignedness, RangeSignedness,
    };

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn int_lit(v: i64) -> HirExpr {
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

    fn arr_repeat(value: HirExpr, count: i64, uninit_ok: bool) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::HeapOwned(Box::new(HirType::I32)),
            HirExprKind::ArrayRepeat {
                value: Box::new(value),
                count: Box::new(int_lit(count)),
                uninit_ok,
                strategy: HirAllocStrategy::default(),
                fill_byte: None,
                headered: false,
            },
        )
    }

    fn decl_arr(local_id: u32, init: HirExpr) -> HirStmt {
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(local_id),
                name: format!("a{local_id}"),
                ty: HirType::HeapOwned(Box::new(HirType::I32)),
                init: Some(init),
                mutability: Mutability::Mutable,
            }),
            sp(),
        )
    }

    fn zero_fill_stmt(dst_id: u32) -> HirStmt {
        HirStmt::new(
            HirStmtKind::ArrayFill(HirArrayFillStmt {
                dst: local(dst_id, HirType::HeapOwned(Box::new(HirType::I32))),
                elem_ty: HirType::I32,
                range: HirRangeBinary {
                    inclusive: false,
                    lo: Box::new(int_lit(0)),
                    hi: Box::new(int_lit(8)),
                    signedness: RangeSignedness::default(),
                },
                value: int_lit(0),
                fill_byte: FillByte::Const(0),
            }),
            sp(),
        )
    }

    /// `let a = i32[8]; <ArrayFill a, 0>` — the calloc already zeroed the
    /// buffer, so the redundant zero-fill is removed.
    #[test]
    fn test_dead_zero_fill_after_calloc_is_removed() {
        let mut block = HirBlock::new(
            vec![
                decl_arr(0, arr_repeat(int_lit(0), 8, false)),
                zero_fill_stmt(0),
            ],
            sp(),
        );
        let mut p = ArrayIdioms {
            aliases: AliasMap::build(&block),
        };
        p.visit_block(&mut block);
        assert_eq!(
            block.stmts.len(),
            1,
            "the redundant zero-fill after a zero ArrayRepeat must be dropped"
        );
    }

    /// `let a = i32[8]` with `uninit_ok = true` is NOT calloc-zeroed —
    /// codegen `malloc`s it raw. Dropping the following `ArrayFill { 0 }`
    /// would expose uninitialised memory, so the peephole must NOT fire.
    /// This pins the order-independence guard (the peephole reads
    /// `uninit_ok`).
    #[test]
    fn test_zero_fill_after_uninit_alloc_is_kept() {
        let mut block = HirBlock::new(
            vec![
                decl_arr(0, arr_repeat(int_lit(0), 8, true)),
                zero_fill_stmt(0),
            ],
            sp(),
        );
        let mut p = ArrayIdioms {
            aliases: AliasMap::build(&block),
        };
        p.visit_block(&mut block);
        assert_eq!(
            block.stmts.len(),
            2,
            "an uninit_ok buffer is raw malloc — its zero-fill must be retained"
        );
    }

    fn store_index(dst_id: u32, idx_id: u32, value: HirExpr) -> HirStmt {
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
                        check: axle_hir::BoundsCheckPolicy::default(),
                    },
                    value: Box::new(value),
                }),
            )),
            sp(),
        )
    }

    fn fill_loop(idx_id: u32, count: i64, body_stmt: HirStmt) -> HirStmt {
        HirStmt::new(
            HirStmtKind::ForOf(HirForOfStmt {
                pattern: HirForPattern::Identifier(LocalId::new(idx_id)),
                iterable: HirExpr::new(
                    HirNodeId::new(0),
                    sp(),
                    HirType::I64,
                    HirExprKind::RangeBinary(HirRangeBinary {
                        inclusive: false,
                        lo: Box::new(int_lit(0)),
                        hi: Box::new(int_lit(count)),
                        signedness: RangeSignedness::default(),
                    }),
                ),
                body: HirBlock::new(vec![body_stmt], sp()),
                bounds_prechecks: Vec::new(),
                has_outer_continue: false,
                meta: Default::default(),
            }),
            sp(),
        )
    }

    /// `for i { a[i] = 0x01010101 }` over a byte-replicable literal (all
    /// four `i32` bytes equal) rewrites to an `ArrayFill` (memset happy
    /// path). A non-replicable literal (e.g. `7` = `07 00 00 00`) would
    /// NOT rewrite — `extract_fill_byte` returns `None`.
    #[test]
    fn test_literal_fill_loop_rewrites_to_array_fill() {
        let body = store_index(0, 1, int_lit(0x0101_0101));
        let stmt = fill_loop(1, 8, body);
        let aliases = AliasMap::build(&HirBlock::new(vec![], sp()));
        let rewritten = try_rewrite_for_of(&stmt, &aliases).expect("literal fill must rewrite");
        assert!(matches!(rewritten.kind, HirStmtKind::ArrayFill(_)));
    }

    /// `for i { a[i] = b[i] }` where `b` is the array `a` itself (same
    /// local) is NOT provably distinct — the copy must stay an
    /// element-wise loop (memcpy on overlapping operands is UB).
    #[test]
    fn test_self_copy_loop_is_not_rewritten() {
        let rhs = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::Index(axle_hir::HirIndexExpr {
                receiver: Box::new(local(0, HirType::HeapOwned(Box::new(HirType::I32)))),
                idx: Box::new(local(1, HirType::I64)),
                idx_signedness: IndexSignedness::default(),
                check: axle_hir::BoundsCheckPolicy::default(),
            }),
        );
        let body = store_index(0, 1, rhs);
        let stmt = fill_loop(1, 8, body);
        let aliases = AliasMap::build(&HirBlock::new(vec![], sp()));
        assert!(
            try_rewrite_for_of(&stmt, &aliases).is_none(),
            "a copy of a buffer onto itself must not become a memcpy"
        );
    }

    /// `dst[idx] = value` over a `T[]` receiver of element type `elem`.
    fn store_index_elem(dst_id: u32, idx_id: u32, value: HirExpr, elem: HirType) -> HirStmt {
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
                        check: axle_hir::BoundsCheckPolicy::default(),
                    },
                    value: Box::new(value),
                }),
            )),
            sp(),
        )
    }

    /// `for i { a[i] = b }` over an `i8` buffer with a loop-invariant
    /// runtime `b` rewrites to an `ArrayFill` whose byte is
    /// `FillByte::Runtime` — memset can carry a runtime byte for a
    /// single-byte element.
    #[test]
    fn test_runtime_byte_fill_over_i8_rewrites_to_runtime_fill() {
        let body = store_index_elem(0, 1, local(2, HirType::I8), HirType::I8);
        let stmt = fill_loop(1, 8, body);
        let aliases = AliasMap::build(&HirBlock::new(vec![], sp()));
        let rewritten = try_rewrite_for_of(&stmt, &aliases).expect("runtime i8 fill must rewrite");
        let HirStmtKind::ArrayFill(fill) = rewritten.kind else {
            panic!("expected ArrayFill");
        };
        assert!(matches!(fill.fill_byte, FillByte::Runtime(_)));
    }

    /// `for i { a[i] = b }` over an `i32` buffer must NOT take the runtime
    /// memset path — a 4-byte element cannot be filled from one runtime
    /// byte (`storage_byte_size != 1`), so the loop is left alone.
    #[test]
    fn test_runtime_byte_fill_over_i32_is_rejected() {
        let body = store_index_elem(0, 1, local(2, HirType::I32), HirType::I32);
        let stmt = fill_loop(1, 8, body);
        let aliases = AliasMap::build(&HirBlock::new(vec![], sp()));
        assert!(
            try_rewrite_for_of(&stmt, &aliases).is_none(),
            "a non-byte-replicable runtime i32 fill must stay a loop"
        );
    }

    /// `for i { a[i] = i }` is not loop-invariant — the value reads the
    /// induction variable, so it varies per iteration and cannot be
    /// hoisted into a single memset byte.
    #[test]
    fn test_runtime_value_reading_induction_is_not_invariant() {
        let body = store_index_elem(0, 1, local(1, HirType::I8), HirType::I8);
        let stmt = fill_loop(1, 8, body);
        let aliases = AliasMap::build(&HirBlock::new(vec![], sp()));
        assert!(
            try_rewrite_for_of(&stmt, &aliases).is_none(),
            "a fill value that reads the induction var is not loop-invariant"
        );
    }

    /// A `FillByte::Runtime` fill following a `calloc` buffer must NOT be
    /// reconciled: the runtime byte is not provably zero (so the fill is
    /// not dead) and not provably non-zero (so the calloc is kept).
    #[test]
    fn test_runtime_fill_after_calloc_is_kept() {
        let i8_arr = HirType::HeapOwned(Box::new(HirType::I8));
        let decl = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(0),
                name: "a".into(),
                ty: i8_arr.clone(),
                init: Some(HirExpr::new(
                    HirNodeId::new(0),
                    sp(),
                    i8_arr.clone(),
                    HirExprKind::ArrayRepeat {
                        value: Box::new(int_lit(0)),
                        count: Box::new(int_lit(8)),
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
        let fill = HirStmt::new(
            HirStmtKind::ArrayFill(HirArrayFillStmt {
                dst: local(0, i8_arr),
                elem_ty: HirType::I8,
                range: HirRangeBinary {
                    inclusive: false,
                    lo: Box::new(int_lit(0)),
                    hi: Box::new(int_lit(8)),
                    signedness: RangeSignedness::default(),
                },
                value: local(2, HirType::I8),
                fill_byte: FillByte::Runtime(local(2, HirType::I8)),
            }),
            sp(),
        );
        let mut block = HirBlock::new(vec![decl, fill], sp());
        let mut p = ArrayIdioms {
            aliases: AliasMap::build(&block),
        };
        p.visit_block(&mut block);
        assert_eq!(
            block.stmts.len(),
            2,
            "a runtime-byte fill after a calloc must keep both the calloc and the fill"
        );
        // The calloc must not be flipped to a raw (uninit_ok) malloc.
        let HirStmtKind::VariableDecl(decl) = &block.stmts[0].kind else {
            panic!("expected the array decl to survive");
        };
        let Some(HirExprKind::ArrayRepeat { uninit_ok, .. }) = decl.init.as_ref().map(|e| &e.kind)
        else {
            panic!("expected an ArrayRepeat init");
        };
        assert!(
            !uninit_ok,
            "a not-provably-non-zero runtime fill must not flip the calloc to raw malloc"
        );
    }
}
