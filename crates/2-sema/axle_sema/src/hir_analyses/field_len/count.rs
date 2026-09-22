//! Premise 2 — every write's count is the same constant.
//!
//! `malloc<T>(N)`, `T[N](v)` and a heap array literal all write
//! `length = N` into the buffer's `[capacity | length]` header at allocation,
//! which is the very word the `Header` guard would have loaded. Any other value
//! — a parameter, a call, another field, `null` — reads as `None`, and `None`
//! disqualifies the field rather than being skipped.

use axle_hir::{HirExpr, HirExprKind, HirGlobal};

use axle_hir_facts::int::const_eval::const_int;

/// The element count an allocation expression writes into its buffer's header,
/// or `None` when the value is not an allocation with a compile-time count.
pub(super) fn allocation_count(globals: &[HirGlobal], value: &HirExpr) -> Option<u64> {
    let count_expr = match &value.kind {
        HirExprKind::MallocArray(m) => &m.count,
        HirExprKind::ArrayRepeat { count, .. } => count,
        HirExprKind::HeapArrayInit { elements, .. } => {
            return u64::try_from(elements.len()).ok().filter(|n| *n > 0)
        }
        _ => return None,
    };
    let n = const_int(globals, count_expr)?;
    // A count above `u32::MAX` has no LLVM array type to be addressed
    // through, and codegen refuses one rather than truncating; leaving it
    // `Header` keeps that door shut.
    u64::try_from(n)
        .ok()
        .filter(|n| *n > 0 && *n <= u64::from(u32::MAX))
}
