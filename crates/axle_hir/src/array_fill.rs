//! Array-fill byte-replication predicate — shared by sema's
//! `transforms::array_idioms` (the rewrite-decision side, "is
//! this literal compatible with a memset?") and codegen's
//! `loops::idiom` (the emission side, "what byte do I pass to
//! `llvm.memset`?").
//!
//! Before this module the two sites carried byte-for-byte
//! duplicates: `storage_byte_size(elem)` + a 30-line predicate
//! that tiled the literal's lowest byte across the element size
//! and compared the mask. A drift between the two — sema accepting
//! a literal codegen would later refuse, or codegen miscomputing
//! a byte sema thought it had pre-validated — would break the
//! array-fill fast path silently. Centralising the logic here
//! kills the drift opportunity by construction; both sites now
//! call `extract_fill_byte` and read either the `Option`'s
//! `.is_some()` (sema) or its inner value (codegen).
//!
//! Lives in `axle_hir` (L1) rather than `axle_common` (also L1)
//! because the predicate is `HirType`- / `HirExpr`-typed —
//! promoting it to `axle_common` would force a dependency from
//! the always-typed predicates onto the HIR data shapes, which
//! is the layering boundary `axle_hir` already owns.

use crate::{HirExpr, HirExprKind, HirType};

/// Storage byte size of a primitive element type that fits the
/// array-fill fast path. Returns `None` for composites, pointer-
/// like payloads, and anything else `llvm.memset` can't replicate
/// from a single byte (strings, arrays, classes, …).
///
/// Stays exact-match (no widening) — both call sites operate on
/// the *declared* element type, which has already been resolved by
/// sema's type checker before the rewrite or emission runs.
pub fn storage_byte_size(elem: &HirType) -> Option<u32> {
    #[allow(clippy::wildcard_enum_match_arm)]
    Some(match elem {
        HirType::Bool | HirType::I8 => 1,
        HirType::I16 => 2,
        HirType::I32 | HirType::F32 | HirType::Char => 4,
        HirType::I64 | HirType::F64 => 8,
        _ => return None,
    })
}

/// Decide whether `value` packed into `elem_ty`'s storage size is
/// a tiling of one byte — the only shape `llvm.memset` can fill in
/// a single call. Returns `Some(byte)` when the rewrite is safe;
/// `None` otherwise. Both callers (sema's rewrite, codegen's
/// emission) must agree on this predicate or the rewrite would
/// route to a defensive guard at -O0 and silently miss the fast
/// path at -O1+.
///
/// The algorithm: convert the literal to a `u64` raw value, take
/// its lowest 8 bits, tile across the storage size, and compare
/// against the masked raw. If they match, the literal IS that byte
/// replicated; if not, memset can't fill it (e.g. a non-zero
/// `i32` like `0x01020304`).
pub fn extract_fill_byte(value: &HirExpr, elem_ty: &HirType) -> Option<u8> {
    let bytes = storage_byte_size(elem_ty)?;
    #[allow(clippy::wildcard_enum_match_arm)]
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
        HirExprKind::FloatLiteral(f) =>
        {
            #[allow(clippy::wildcard_enum_match_arm)]
            match elem_ty {
                HirType::F32 => (*f as f32).to_bits() as u64,
                HirType::F64 => f.to_bits(),
                _ => return None,
            }
        }
        _ => return None,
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
    if (raw & mask) == (tiled & mask) {
        Some(lowest)
    } else {
        None
    }
}
