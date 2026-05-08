//! Statement-level idiom recognition: rewrite `for i of lo..hi`
//! loops whose body is a single `arr[i] = byte_const` or
//! `dst[i] = src[i]` into `HirStmtKind::ArrayFill` /
//! `HirStmtKind::ArrayCopy`. Codegen lowers the new variants to
//! `@llvm.memset` / `@llvm.memcpy` directly.
//!
//! Audit `AXLE_HIR_AUDIT_REPORT.md` §3.5. The matching used to live
//! in `axle_codegen::hir_codegen::loops::idiom`, which inspected
//! loop bodies and short-circuited the scalar emission. The matcher
//! itself is a pure HIR walk — moving it to sema keeps codegen on
//! the principle "transcribe the HIR you're given, no body-shape
//! recognition".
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
//!     receiver of the same element type. Same-buffer copies pass
//!     the rewrite (the `arr[i] = arr[i]` no-op) — codegen catches
//!     the SSA-equal case and emits nothing.

use axle_hir::visitor::{walk_hir_block_mut, HirVisitMut};
use axle_hir::{
    HirArrayCopyStmt, HirArrayFillStmt, HirAssignExpr, HirBlock, HirExpr, HirExprKind,
    HirForOfStmt, HirForPattern, HirIndexExpr, HirLValue, HirProgram, HirRangeBinary, HirStmt,
    HirStmtKind, HirType, LocalId,
};

pub fn run(program: &mut HirProgram) {
    let mut p = ArrayIdioms;
    p.visit_program(program);
}

struct ArrayIdioms;

impl HirVisitMut for ArrayIdioms {
    fn visit_block(&mut self, block: &mut HirBlock) {
        // Bottom-up: rewrite inner blocks first. The outer loop's
        // body is rewritten *before* we examine its parent — so a
        // nested matchable idiom collapses to ArrayFill / ArrayCopy
        // and the outer for-of (if any) sees the rewritten form.
        walk_hir_block_mut(self, block);
        for i in 0..block.stmts.len() {
            if let Some(rewritten) = try_rewrite_for_of(&block.stmts[i]) {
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
        // Audit `AXLE_OPT_GAPS_INTENSIVE.md` HIGH-01.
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
        HirExprKind::ArrayRepeat { value, count: _ } => is_zero_byte_literal_any(value),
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
    matches!(&value.kind, HirExprKind::FloatLiteral(f) if *f == 0.0
        && matches!(elem_ty, HirType::F32 | HirType::F64))
}

/// Returns `Some(stmt)` when `stmt` is a `for i of lo..hi { … }`
/// whose body matches the fill or copy shape; the returned stmt is
/// the corresponding `ArrayFill` / `ArrayCopy`.
fn try_rewrite_for_of(stmt: &HirStmt) -> Option<HirStmt> {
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
        HirLValue::Index { receiver, idx } => (receiver.as_ref(), idx.as_ref()),
        _ => return None,
    };
    if !is_local_with_id(idx, induction) {
        return None;
    }
    if !receiver.ty.is_pointer_like() {
        return None;
    }
    let elem_ty = receiver.ty.peel_indexable()?.clone();

    if is_byte_replicable_literal(&assign.value, &elem_ty) {
        return Some(HirStmt::new(
            HirStmtKind::ArrayFill(HirArrayFillStmt {
                dst: receiver.clone(),
                elem_ty,
                range: clone_range(range),
                value: (*assign.value).clone(),
            }),
            stmt.span,
        ));
    }

    if let Some(src_recv) = matching_index_load(&assign.value, induction) {
        if !src_recv.ty.is_pointer_like() {
            return None;
        }
        if !same_element_type(&receiver.ty, &src_recv.ty) {
            return None;
        }
        return Some(HirStmt::new(
            HirStmtKind::ArrayCopy(HirArrayCopyStmt {
                dst: receiver.clone(),
                src: src_recv.clone(),
                elem_ty,
                range: clone_range(range),
            }),
            stmt.span,
        ));
    }

    None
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

fn matching_index_load(value: &HirExpr, induction: LocalId) -> Option<&HirExpr> {
    match &value.kind {
        HirExprKind::Index(HirIndexExpr { receiver, idx }) if is_local_with_id(idx, induction) => {
            Some(receiver.as_ref())
        }
        _ => None,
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

/// Storage byte size of an element type — only the primitives the
/// memset emitter accepts. Anything else (composites, pointer-like
/// payloads) returns `None` and disqualifies the fill rewrite.
fn storage_byte_size(elem: &HirType) -> Option<u32> {
    Some(match elem {
        HirType::Bool | HirType::I8 => 1,
        HirType::I16 => 2,
        HirType::I32 | HirType::F32 | HirType::Char => 4,
        HirType::I64 | HirType::F64 => 8,
        _ => return None,
    })
}

/// `true` iff `value` is a literal HIR expression whose storage
/// bytes (for `elem_ty`) are all identical — the only shape that
/// memset can fill in one call. Mirrors codegen's
/// `try_extract_byte_from_hir`; both must agree on the predicate so
/// codegen's defensive guard never fires in production.
fn is_byte_replicable_literal(value: &HirExpr, elem_ty: &HirType) -> bool {
    let Some(bytes) = storage_byte_size(elem_ty) else {
        return false;
    };
    let raw: u64 = match &value.kind {
        HirExprKind::IntLiteral(v) => *v as u64,
        HirExprKind::BoolLiteral(b) => {
            if *b {
                1
            } else {
                0
            }
        }
        HirExprKind::CharLiteral(c) => *c as u32 as u64,
        HirExprKind::NullLiteral => 0,
        HirExprKind::FloatLiteral(f) => match elem_ty {
            HirType::F32 => (*f as f32).to_bits() as u64,
            HirType::F64 => f.to_bits(),
            _ => return false,
        },
        _ => return false,
    };
    let lowest = (raw & 0xFF) as u8;
    let mut tiled: u64 = 0;
    for i in 0..bytes {
        tiled |= (lowest as u64) << (i * 8);
    }
    let mask: u64 = if bytes >= 8 {
        u64::MAX
    } else {
        (1u64 << (bytes * 8)) - 1
    };
    (raw & mask) == (tiled & mask)
}

fn clone_range(r: &HirRangeBinary) -> HirRangeBinary {
    HirRangeBinary {
        inclusive: r.inclusive,
        lo: r.lo.clone(),
        hi: r.hi.clone(),
    }
}
