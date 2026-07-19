//! Three-way-compare fold: `compare(a, b) <OP> 0` → `a <OP> b`.
//!
//! Recognises a comparison whose one side is the builtin `compare(a, b)`
//! (the introsort driver, returning -1/0/1) and whose other side is the
//! literal `0`, and rewrites it into the direct comparison of the two
//! operands. A sibling of the parent [`super`] peephole catalogue,
//! extracted to keep each file single-responsibility.
//!
//! Entry: any bool-typed `HirExpr` the parent dispatcher hands to
//! [`fold`]. Exit: the node is a plain `CmpBinary(a, b)` when the pattern
//! matched, otherwise untouched.

use axle_common::abi::fn_name;
use axle_hir::{CmpOp, HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirType};

/// `compare(a, b) <OP> 0` → `a <OP> b`, and the mirror
/// `0 <OP> compare(a, b)` → `a flip(OP) b`.
///
/// The three-way `compare` builtin returns -1/0/1, so `compare(a, b) < 0`
/// holds exactly when `a < b`, `== 0` exactly when `a == b`, and likewise
/// for every predicate. Folding to the direct comparison replaces the
/// 3-way lowering (two `icmp` + two `zext i32` + `sub` + a final `icmp`)
/// with a single `icmp`; it matters at -O0, where LLVM runs no instcombine
/// to collapse the chain. Returns whether the rewrite fired.
///
/// Gated to integer (`i8`..`i64`) operands — the domain where `compare`'s
/// result and the direct predicate agree exactly. `float`, `string`,
/// `bool`, `char`, and user operands are refused:
///
///   * **float** — `compare` implements a NaN-*last total order*
///     (`compare(NaN, NaN) == 0`, `compare(y, NaN) == -1`), which diverges
///     from IEEE `fcmp`: `NaN == NaN` is false and `y < NaN` is false. The
///     fold would silently change NaN behaviour, so floats are excluded
///     (the same NaN caution the reflexive / inversion folds apply).
///   * **string / bool / user** — sema does not lower `<` on them (a `<`
///     on a `string` is a sema error), so the `compare` call (string →
///     `__stringCompare`) must survive.
///
/// Mixed operand types are refused too, so the synthesised comparison
/// never needs an implicit widening the fold cannot express.
pub(super) fn fold(expr: &mut HirExpr) -> bool {
    let HirExprKind::CmpBinary(cb) = &expr.kind else {
        return false;
    };
    // Locate the `compare(a, b)` side and require a literal `0` on the
    // other; `compare_on_left` decides whether the mirror flips the op.
    let (compare_on_left, call) = match (as_compare_call(&cb.lhs), as_compare_call(&cb.rhs)) {
        (Some(c), _) if super::literal_eq(&cb.rhs, 0) => (true, c),
        (_, Some(c)) if super::literal_eq(&cb.lhs, 0) => (false, c),
        _ => return false,
    };
    let (a, b) = (&call.args[0], &call.args[1]);
    // Same-typed, directly-comparable operands only (see doc-comment).
    if a.ty != b.ty || !is_directly_comparable(&a.ty) {
        return false;
    }
    let op = if compare_on_left {
        cb.op
    } else {
        flip_cmp(cb.op)
    };
    let unified_ty = a.ty.clone();
    // Reproduce the witness the normal `a <OP> b` carries: a pure function
    // of the operand type (the `scalar_signedness` analysis re-stamps it
    // identically after every transform).
    let signedness = unified_ty.scalar_signedness();
    let lhs = Box::new(a.clone());
    let rhs = Box::new(b.clone());
    expr.kind = HirExprKind::CmpBinary(axle_hir::HirCmpBinary {
        signedness,
        op,
        lhs,
        rhs,
        unified_ty,
    });
    true
}

/// `Some(call)` when `expr` is a call to the three-way `compare` builtin
/// with exactly two arguments. `name_for` is an O(1) index lookup, so the
/// builtin identity check costs nothing on the non-`compare` path.
fn as_compare_call(expr: &HirExpr) -> Option<&HirCallExpr> {
    let HirExprKind::Call(call) = &expr.kind else {
        return None;
    };
    let HirCallTarget::Builtin(id) = call.target else {
        return None;
    };
    if axle_hir::builtins::name_for(id) == Some(fn_name::COMPARE) && call.args.len() == 2 {
        Some(call)
    } else {
        None
    }
}

/// Swap the operands of a comparison — `a < b` ≡ `b > a`. Used for the
/// mirror `0 <OP> compare(a, b)`: moving `compare` to the left flips the
/// predicate.
fn flip_cmp(op: CmpOp) -> CmpOp {
    match op {
        CmpOp::Eq => CmpOp::Eq,
        CmpOp::NotEq => CmpOp::NotEq,
        CmpOp::Less => CmpOp::Greater,
        CmpOp::LessEq => CmpOp::GreaterEq,
        CmpOp::Greater => CmpOp::Less,
        CmpOp::GreaterEq => CmpOp::LessEq,
    }
}

/// `true` for the operand types where `compare(a, b) <OP> 0` and the
/// direct `a <OP> b` agree exactly: the signed integers (`i8`..`i64`).
/// `char` is excluded even though it is orderable: the `compare` builtin
/// lowers `char` as *unsigned* (`icmp ult`, see `builtins::cmp3`), but a
/// synthesised `CmpBinary` is re-stamped `Signed` by the later
/// `scalar_signedness` analysis (`Char.scalar_signedness() == Signed`),
/// so the fold would emit `icmp slt` and silently diverge from the
/// builtin on codepoints ≥ 2^31. Floats are excluded because `compare`
/// imposes a NaN-last total order that IEEE `fcmp` does not honour;
/// `string` / `bool` / user types are excluded because sema does not lower
/// an ordering on them, so their `compare` call must be preserved.
fn is_directly_comparable(ty: &HirType) -> bool {
    ty.is_integer()
}
