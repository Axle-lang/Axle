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
//! matched, otherwise untouched — with its `signedness` left at `Default`,
//! because the witness is `scalar_signedness`'s to stamp, not a transform's
//! to derive. That analysis runs after every post-check transform
//! (`whole_order` pins `peephole_cleanup` ahead of it), so the synthesised
//! node is stamped like a source-written `a <OP> b` before codegen reads it.

use axle_common::abi::fn_name;
use axle_hir::{builtins, CmpOp, HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirType};

/// `compare(a, b) <OP> 0` → `a <OP> b`, and the mirror
/// `0 <OP> compare(a, b)` → `a flip(OP) b`.
///
/// The three-way `compare` builtin returns -1/0/1, so `compare(a, b) < 0`
/// holds exactly when `a < b`, `== 0` exactly when `a == b`, and likewise
/// for every predicate. Folding to the direct comparison replaces the
/// 3-way lowering (two `icmp` + two `zext i32` + `sub` + a final `icmp`)
/// with a single `icmp`, and does it in the HIR the later sema passes read
/// rather than in the IR instcombine gets to. Returns whether the rewrite
/// fired.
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
    // The arity is checked here, where the operands are read, so the guard
    // is local to its use rather than two functions away in `as_compare_call`.
    let [a, b] = call.args.as_slice() else {
        return false;
    };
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
    let lhs = Box::new(a.clone());
    let rhs = Box::new(b.clone());
    // `signedness` is not derived here: `scalar_signedness` stamps every
    // `CmpBinary` after the post-check transforms, this node included, and a
    // value computed in a transform would be a second answer to the same
    // question (CONV-001) — right only while the analysis still overwrote it.
    expr.kind = HirExprKind::CmpBinary(axle_hir::HirCmpBinary {
        signedness: Default::default(),
        op,
        lhs,
        rhs,
        unified_ty,
    });
    true
}

/// `Some(call)` when `expr` is a call to the three-way `compare` builtin.
/// The arity is not asked here — [`fold`] destructures the two operands
/// where it reads them, so the guard sits at its use rather than two
/// functions away. `name_for` is an O(1) index lookup, so the builtin
/// identity check costs nothing on the non-`compare` path.
///
/// The identity is the builtin named `compare`, and the fold assumes that
/// builtin is the -1/0/1 three-way order — the one `fn_name::COMPARE`
/// documents. A `HirCallTarget::Builtin` is the only shape admitted, so a
/// user function of the same name never reaches the fold.
fn as_compare_call(expr: &HirExpr) -> Option<&HirCallExpr> {
    let HirExprKind::Call(call) = &expr.kind else {
        return None;
    };
    let HirCallTarget::Builtin(id) = call.target else {
        return None;
    };
    if builtins::name_for(id) == Some(fn_name::COMPARE) {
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
