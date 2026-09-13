//! Reconcile a freshly-emitted `ArrayFill` with the allocation right
//! before it.
//!
//! `let dst = T[N]` lowers to `calloc`, which writes zero to every byte;
//! the `ArrayFill` its follow-up loop collapsed into writes every byte
//! again. One of the two is always redundant, and which one depends on the
//! fill byte:
//!
//! * a **zero** fill repeats what the calloc already did → drop the fill;
//! * a **non-zero** exhaustive fill overwrites all of it → drop the calloc
//!   (flip `uninit_ok`, so codegen mallocs raw memory).
//!
//! The two cases are mutually exclusive by their fill byte, so a single
//! forward scan settles both. Anything short of an exhaustive cover keeps
//! the calloc: a partial fill would leave raw heap bytes readable.

use axle_hir::{FillByte, HirBlock, HirExpr, HirExprKind, HirRangeBinary, HirStmt, HirStmtKind};

use crate::hir_analyses::alloc_routing::array_repeat_freed_when_uninit;

/// Drop whichever of the `calloc` / `ArrayFill` pair is the redundant
/// write, for every adjacent pair in `block`.
pub(super) fn reconcile(block: &mut HirBlock) {
    let mut i = 1;
    while i < block.stmts.len() {
        if is_dead_zero_fill_after_calloc(&block.stmts[i - 1], &block.stmts[i]) {
            block.stmts.remove(i);
        } else {
            i += 1;
        }
    }
    for i in 1..block.stmts.len() {
        if fill_covers_whole_buffer(&block.stmts[i - 1], &block.stmts[i]) {
            flip_uninit_ok(&mut block.stmts[i - 1]);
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
    // The fill must write zero bytes. `fill_byte` is the emitted truth
    // (the byte codegen memsets — `loops/idiom.rs` reads only this field),
    // so test it directly rather than re-decoding `fill.value`: a memset
    // of a constant `0x00` over a calloc-zeroed buffer is the redundant
    // write. A `FillByte::Runtime` byte is not provably zero, so it is
    // never elided here.
    matches!(fill.fill_byte, FillByte::Const(0))
}

/// `true` when `init` is a heap-array allocator that produces a
/// fully zero-initialised buffer. Codegen lowers a `T[N](0)` with
/// `uninit_ok == false` via `calloc(count, sizeof(elem))`, so the
/// initial bytes are guaranteed zero — see
/// `aggregates::array::try_calloc_buffer`.
///
/// The `uninit_ok` guard makes the dead-fill peephole independent of
/// pass order. Codegen's *only* path that leaves an `ArrayRepeat`
/// buffer uninitialised is `if uninit_ok { malloc without fill }`
/// (`aggregates::array::repeat`). Today `uninit_alloc` runs in
/// `run_post_check`, after this pre-check pass, so `uninit_ok` is still
/// `false` here and the behaviour is unchanged. Reading the flag
/// anyway keeps the elimination correct should that ordering ever move:
/// dropping an `ArrayFill { 0 }` in front of an `uninit_ok` buffer
/// would expose raw heap memory to user code.
fn is_zero_initialised_alloc(init: &HirExpr) -> bool {
    match &init.kind {
        // `T[N]` (no value) → calloc by default, unless the zero-fill was
        // dropped (`uninit_ok`), in which case the buffer is raw malloc.
        HirExprKind::ArrayRepeat {
            value, uninit_ok, ..
        } => !*uninit_ok && is_zero_byte_literal_any(value),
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

/// `true` when `cur` is an `ArrayFill` whose bytes cover every element of
/// the buffer `prev` allocates, and dropping that buffer's zero-fill is
/// safe.
///
/// The three conditions, in order of what they protect:
///
/// * the fill is **exhaustive** — `0..count` (or `0..=count-1`) over the
///   very buffer `prev` declares. A partial fill would leave raw heap
///   bytes readable;
/// * the fill writes a **non-zero** byte. A zero fill over a calloc is the
///   dead write the peephole above already removed;
/// * the buffer, once its fill is dropped, still routes to a tier
///   `drop_insertion` frees (`array_repeat_freed_when_uninit`). A stack
///   buffer registers no free, so flipping it would malloc something
///   nobody releases.
fn fill_covers_whole_buffer(prev: &HirStmt, cur: &HirStmt) -> bool {
    let HirStmtKind::ArrayFill(fill) = &cur.kind else {
        return false;
    };
    // Only a constant, non-zero byte overwrites the calloc. A
    // `FillByte::Const(0)` is the dead-write case the peephole above
    // already removed; a `FillByte::Runtime` byte is not provably
    // non-zero, so it does no calloc reconciliation and the calloc is
    // kept (always sound — the raw-malloc flip would risk exposing an
    // unwritten byte the runtime value can't be proven to cover here).
    if !matches!(fill.fill_byte, FillByte::Const(b) if b != 0) {
        return false;
    }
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
    let HirExprKind::ArrayRepeat {
        value,
        count,
        uninit_ok,
        ..
    } = &init.kind
    else {
        return false;
    };
    if *uninit_ok {
        return false;
    }
    if !range_covers(&fill.range, count) {
        return false;
    }
    array_repeat_freed_when_uninit(value, count)
}

/// `true` when `range` visits every index of a `count`-element buffer:
/// `0..count`, or the inclusive `0..=count-1`. Both bounds must be
/// literals — a symbolic count is left to `uninit_alloc`, which proves
/// the equality on the un-rewritten `for-of`.
fn range_covers(range: &HirRangeBinary, count: &HirExpr) -> bool {
    let (Some(lo), Some(hi), Some(n)) = (
        range.lo.as_int_literal(),
        range.hi.as_int_literal(),
        count.as_int_literal(),
    ) else {
        return false;
    };
    lo == 0 && hi == if range.inclusive { n - 1 } else { n }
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
