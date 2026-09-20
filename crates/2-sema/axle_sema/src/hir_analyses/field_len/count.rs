//! Premise 2 — every write's count is the same constant.
//!
//! `malloc<T>(N)`, `T[N](v)` and a heap array literal all write
//! `length = N` into the buffer's `[capacity | length]` header at allocation,
//! which is the very word the `Header` guard would have loaded. Any other value
//! — a parameter, a call, another field, `null` — reads as `None`, and `None`
//! disqualifies the field rather than being skipped.

use axle_hir::{HirConstValue, HirExpr, HirExprKind, HirGlobal};

use axle_hir_facts::int::transfers::{arith_binary, bit_binary};
use axle_hir_facts::int::ty_range::int_type_range;
use axle_sema_kernel::interval::Interval;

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
///
/// A computed node is folded through the interval domain's own transfer, not
/// by evaluating it here: `+`, `-`, `*` and `<<` wrap, and `INT_MIN / -1`
/// overflows, so the exact value the register holds is a question the shared
/// transfer already answers for every other consumer of a range. A node whose
/// transfer answers anything wider than one value is refused, which is the
/// same direction the cast check fails in — a count that is merely *bounded*
/// would name a buffer the allocation never had.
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
        HirExprKind::ArithBinary(b) => {
            let lhs = Interval::constant(const_int(globals, &b.lhs)?);
            let rhs = Interval::constant(const_int(globals, &b.rhs)?);
            singleton(arith_binary(b.op, lhs, rhs, int_type_range(&e.ty)))
        }
        // `2 * N` reaches the HIR as `N << 1`, so the tables of a symbol
        // alphabet are spelled with this node and not the one above.
        HirExprKind::BitBinary(b) => {
            let lhs = Interval::constant(const_int(globals, &b.lhs)?);
            let rhs = Interval::constant(const_int(globals, &b.rhs)?);
            singleton(bit_binary(b, lhs, rhs, int_type_range(&e.ty)))
        }
        _ => None,
    }
}

/// The one value an interval holds. `⊥` and a range wider than a point both
/// answer `None` — an unknown count disqualifies the field, which is the
/// premise this pass may not weaken.
fn singleton(i: Interval) -> Option<i128> {
    match i {
        Interval::Range { lo, hi } if lo == hi => Some(lo),
        Interval::Range { .. } | Interval::Empty => None,
    }
}
