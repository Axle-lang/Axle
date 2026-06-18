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

use alias::{peel_local, AliasMap};

use axle_common::limits::MEMCPY_INLINE_MAX_BYTES;
use axle_hir::visitor::{walk_hir_block_mut, HirVisitMut};
use axle_hir::{
    ArrayBulkMode, HirArrayCopyStmt, HirArrayFillStmt, HirAssignExpr, HirBlock, HirExpr,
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
            if let Some(rewritten) = try_rewrite_for_of(&block.stmts[i], &self.aliases) {
                block.stmts[i] = rewritten;
            }
        }
        // Post-pass: drop a `ArrayFill { value: 0, dst }` when the
        // immediately-preceding statement is a `let dst : T[N] = T[N]`
        // (or `T[N](0)`). Sema lowers the bare `T[N]` initialiser to a
        // `calloc` (`aggregates::array::try_calloc_buffer` in codegen),
        // which already zero-fills the buffer. The follow-up
        // `for (i of 0..N) { dst[i] = 0 }` peephole-becomes
        // `ArrayFill(0)` and would otherwise re-zero the same memory.
        let mut i = 1;
        while i < block.stmts.len() {
            if is_dead_zero_fill_after_calloc(&block.stmts[i - 1], &block.stmts[i]) {
                block.stmts.remove(i);
            } else {
                i += 1;
            }
        }
    }
}

/// `true` when `prev` is a `let dst = T[N]()` with a zero-replicable
/// init AND `cur` is an `ArrayFill { dst, value: 0 }` targeting the
/// same local — the second write is a no-op since calloc already
/// zeroed every byte.
fn is_dead_zero_fill_after_calloc(prev: &HirStmt, cur: &HirStmt) -> bool {
    let HirStmtKind::ArrayFill(fill) = &cur.kind else {
        return false;
    };
    let HirExprKind::Local(dst_id) = &fill.dst.kind else {
        return false;
    };
    let HirStmtKind::VariableDecl(decl) = &prev.kind else {
        return false;
    };
    if decl.local != *dst_id {
        return false;
    }
    let Some(init) = &decl.init else {
        return false;
    };
    if !is_zero_initialised_alloc(init) {
        return false;
    }
    // Fill value must also be byte-zero.
    is_zero_byte_literal(&fill.value, &fill.elem_ty)
}

/// `true` when `init` is a heap-array allocator that produces a
/// fully zero-initialised buffer. Codegen lowers both shapes via
/// `calloc(count, sizeof(elem))`, so the initial bytes are guaranteed
/// zero — see `aggregates::array::try_calloc_buffer`.
fn is_zero_initialised_alloc(init: &HirExpr) -> bool {
    match &init.kind {
        // `T[N]` (no value) → calloc by default.
        HirExprKind::ArrayRepeat { value, .. } => is_zero_byte_literal_any(value),
        // `malloc<T>(N)` is NOT zero-initialised; explicit `T[N](0)`
        // gets the calloc path via `ArrayRepeat`. The `MallocArray`
        // codegen does NOT zero by default, so don't peephole it.
        _ => false,
    }
}

/// Zero-byte check that doesn't need to know the elem type — works
/// against the post-array-idioms `ArrayFill.value` shape.
fn is_zero_byte_literal_any(value: &HirExpr) -> bool {
    matches!(
        &value.kind,
        HirExprKind::IntLiteral(0)
            | HirExprKind::BoolLiteral(false)
            | HirExprKind::CharLiteral('\0')
            | HirExprKind::NullLiteral
    )
}

/// Same as [`is_zero_byte_literal_any`] but additionally requires
/// the value to be byte-replicable for `elem_ty` (so `0.0_f32` is
/// accepted as zero-bits but other floats aren't).
fn is_zero_byte_literal(value: &HirExpr, elem_ty: &HirType) -> bool {
    if is_zero_byte_literal_any(value) {
        return true;
    }
    matches!(&value.kind, HirExprKind::FloatLiteral(f) if *f == 0.0 && elem_ty.is_float())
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

    if let Some(fill_byte) = axle_hir::array_fill::extract_fill_byte(&assign.value, &elem_ty) {
        return Some(HirStmt::new(
            HirStmtKind::ArrayFill(HirArrayFillStmt {
                dst: receiver.clone(),
                elem_ty,
                range: clone_range(range),
                value: (*assign.value).clone(),
                fill_byte,
            }),
            stmt.span,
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
            stmt.span,
        ));
    }

    None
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
        | PlaceRef::This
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
