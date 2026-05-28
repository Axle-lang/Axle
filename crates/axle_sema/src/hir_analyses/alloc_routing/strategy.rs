//! Pure classifier: from an allocation site's HIR shape and the
//! configured thresholds, decide which [`HirAllocStrategy`] codegen
//! will emit. Centralising the logic here turns codegen into a
//! transcripteur — it dispatches on the variant, never re-computes
//! the routing.
//!
//! The decision mirrors the historic codegen waterfall:
//!
//! 1. `T[N](v)` with constant `N`, constant byte size for the
//!    element, `N * size ≤ STACK_ALLOC_BYTES_MAX`, byte-replicable
//!    fill → [`HirAllocStrategy::StackAlloca`].
//! 2. `T[N](0)` with both constants, total `≥ HUGE_PAGE_MIN_BYTES`
//!    → [`HirAllocStrategy::HugeCalloc`].
//! 3. `T[N](0)` with both constants, total below huge threshold →
//!    [`HirAllocStrategy::LibcCalloc`].
//! 4. `T[N](v)` (non-zero fill, both constants, total ≥ huge) or
//!    `malloc<T>(N)` with constant total ≥ huge → [`HirAllocStrategy::HugeAlloc`].
//! 5. Everything else → [`HirAllocStrategy::LibcMalloc`].
//!
//! Shared / arena / FFI-handle allocations always route to their
//! dedicated variant — the codegen had no choice there either.

use axle_common::limits::STACK_ALLOC_BYTES_MAX;
use axle_hir::{
    HirAllocStrategy, HirExpr, HirExprKind, HirMallocArray, HirType, MallocRuntimeCheck,
};

/// Static byte size of an HIR primitive type, matching codegen's
/// `static_size_bytes` over the *storage* representation (`Bool`
/// widens to `i8`, `Char` is `i32`). Returns `None` for composite
/// or user types — those skip the constant-folded fast paths.
pub(super) fn static_size_bytes(ty: &HirType) -> Option<u64> {
    match ty {
        HirType::I8 | HirType::Bool => Some(1),
        HirType::I16 => Some(2),
        HirType::I32 | HirType::F32 | HirType::Char => Some(4),
        HirType::I64 | HirType::F64 => Some(8),
        HirType::Ptr(_) => Some(8),
        _ => None,
    }
}

/// Sema-side mirror of codegen `should_use_huge_allocator(total)`.
pub(super) fn use_huge_allocator(total_bytes: u64) -> bool {
    total_bytes >= axle_common::abi::symbol::HUGE_PAGE_MIN_BYTES
}

/// Extract a positive constant integer value from a HIR expression,
/// or `None` for dynamic / negative / non-literal counts.
pub(super) fn const_count(expr: &HirExpr) -> Option<u64> {
    match &expr.kind {
        HirExprKind::IntLiteral(n) if *n >= 0 => Some(*n as u64),
        _ => None,
    }
}

/// Bit width in bits of an HIR primitive integer / float type, after
/// the storage widening codegen applies. Bool widens to `i8` (8 bits),
/// Char is `i32` (32 bits).
fn primitive_bit_width(ty: &HirType) -> Option<u32> {
    match ty {
        HirType::I8 | HirType::Bool => Some(8),
        HirType::I16 => Some(16),
        HirType::I32 | HirType::Char | HirType::F32 => Some(32),
        HirType::I64 | HirType::F64 | HirType::Ptr(_) => Some(64),
        _ => None,
    }
}

/// Sema-side mirror of codegen `byte_replicable_fill_byte`: extract
/// the repeating byte of a constant fill value, or `None` for
/// non-constant / non-replicable patterns. Mirrors the codegen
/// algorithm bit-for-bit so [`decide_array_repeat`] picks the same
/// stack/calloc/malloc tier as the historic codegen waterfall.
fn byte_replicable_fill_byte(value: &HirExpr) -> Option<u8> {
    let (raw, width) = match &value.kind {
        HirExprKind::IntLiteral(n) => (*n as u64, primitive_bit_width(&value.ty)?),
        HirExprKind::BoolLiteral(b) => (if *b { 1 } else { 0 }, 8),
        HirExprKind::CharLiteral(c) => (*c as u32 as u64, 32),
        // IEEE-754 quirk: `+0.0 == -0.0` is `true`, but the two
        // values have different bit patterns (the sign bit lives in
        // the top byte of `-0.0`). Only `+0.0` is byte-replicable —
        // gating with `is_sign_negative` matches codegen's
        // `byte_replicable_fill_byte` for `FloatValue`. Without this
        // gate sema would stamp `StackAlloca` on a `f64[N](-0.0)`
        // site that codegen rejects as not byte-replicable.
        HirExprKind::FloatLiteral(f) if *f == 0.0 && !f.is_sign_negative() => {
            return Some(0);
        }
        HirExprKind::NullLiteral => return Some(0),
        _ => return None,
    };
    if width == 0 || width > 64 {
        return None;
    }
    let lowest = (raw & 0xFF) as u8;
    let bytes = (width / 8).max(1);
    let mut tiled: u64 = 0;
    for i in 0..bytes {
        tiled |= (lowest as u64) << (i * 8);
    }
    let mask = if width >= 64 {
        u64::MAX
    } else {
        (1u64 << width) - 1
    };
    if (raw & mask) == (tiled & mask) {
        Some(lowest)
    } else {
        None
    }
}

/// Decide the strategy for `HirExprKind::ArrayRepeat { value, count, uninit_ok, .. }`.
///
/// `value.ty` is the element type *before* storage widening — the
/// classifier uses [`static_size_bytes`] which accounts for the
/// widening (`Bool` → 1 byte, `Char` → 4 bytes, …).
pub(super) fn decide_array_repeat(
    value: &HirExpr,
    count: &HirExpr,
    uninit_ok: bool,
) -> HirAllocStrategy {
    let (Some(count_const), Some(elem_size)) = (const_count(count), static_size_bytes(&value.ty))
    else {
        return HirAllocStrategy::LibcMalloc;
    };
    let Some(total) = elem_size.checked_mul(count_const) else {
        return HirAllocStrategy::LibcMalloc;
    };

    // `uninit_ok` (set by `uninit_alloc`) skips the fill entirely.
    // Routing becomes a plain malloc / huge_alloc decision.
    if uninit_ok {
        if use_huge_allocator(total) {
            return HirAllocStrategy::HugeAlloc;
        }
        return HirAllocStrategy::LibcMalloc;
    }

    let fill_byte = byte_replicable_fill_byte(value);
    let zero_fill = fill_byte == Some(0);

    // Stack-alloca fast path: byte-replicable fill + total ≤ stack
    // threshold. Codegen mirrors this exact precondition via
    // `byte_replicable_fill_byte` + `total <= STACK_ALLOC_BYTES_MAX`.
    if fill_byte.is_some() && total <= STACK_ALLOC_BYTES_MAX {
        return HirAllocStrategy::StackAlloca;
    }
    // Zero-fill above stack threshold → calloc tier.
    if zero_fill {
        if use_huge_allocator(total) {
            return HirAllocStrategy::HugeCalloc;
        }
        return HirAllocStrategy::LibcCalloc;
    }
    // Non-zero fill (replicable or otherwise) above the stack
    // threshold: codegen takes the malloc + memset / open-coded
    // loop path. Pick the alloc tier on size.
    if use_huge_allocator(total) {
        HirAllocStrategy::HugeAlloc
    } else {
        HirAllocStrategy::LibcMalloc
    }
}

/// Decide the strategy + runtime guard for `malloc<T>(count)`.
pub(super) fn decide_malloc_array(m: &HirMallocArray) -> (HirAllocStrategy, MallocRuntimeCheck) {
    let runtime_check = if matches!(&m.count.kind, HirExprKind::IntLiteral(n) if *n > 0) {
        MallocRuntimeCheck::None
    } else {
        MallocRuntimeCheck::RequireNonZero
    };
    let strategy = match (const_count(&m.count), static_size_bytes(&m.elem)) {
        (Some(count_const), Some(elem_size)) => match elem_size.checked_mul(count_const) {
            Some(total) if use_huge_allocator(total) => HirAllocStrategy::HugeAlloc,
            _ => HirAllocStrategy::LibcMalloc,
        },
        _ => HirAllocStrategy::LibcMalloc,
    };
    (strategy, runtime_check)
}
