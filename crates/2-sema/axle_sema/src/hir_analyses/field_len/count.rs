//! Premise 2 — every write's count is the same constant.
//!
//! `malloc<T>(N)`, `T[N](v)` and a heap array literal all write
//! `length = N` into the buffer's `[capacity | length]` header at allocation,
//! which is the very word the `Header` guard would have loaded. Any other value
//! — a parameter, a call, another field, `null` — reads as `None`, and `None`
//! disqualifies the field rather than being skipped.

use axle_hir::{HirConstValue, HirExpr, HirExprKind, HirGlobal};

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

/// The compile-time value of an integer count expression.
///
/// A global is read at its initialiser because `HirLValue` has no `Global`
/// variant: a top-level binding is written once, where it is declared.
///
/// A cast is followed only while it cannot change the value: codegen allocates
/// the *runtime* result of `count`, so folding a narrowing cast would name a
/// buffer larger than the one allocated — the direction that un-guards an
/// overrun.
fn const_int(globals: &[HirGlobal], e: &HirExpr) -> Option<i128> {
    match &e.kind {
        HirExprKind::IntLiteral(n) => Some(*n),
        HirExprKind::Global(id) => match globals.get(id.0 as usize)?.init {
            HirConstValue::Int(n) => Some(n),
            _ => None,
        },
        HirExprKind::Cast(c) => {
            let n = const_int(globals, &c.expr)?;
            c.to.int_kind()?.contains(n).then_some(n)
        }
        _ => None,
    }
}
