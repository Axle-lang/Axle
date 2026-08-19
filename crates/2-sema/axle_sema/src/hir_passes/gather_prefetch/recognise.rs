//! Which indexed reads are a gather this pass can look ahead of.
//!
//! Every clause answers *no* by default: a shape not positively recognised is
//! left alone, which costs a hint and nothing else.

use axle_hir::visitor::{walk_hir_block, walk_hir_expr, HirVisit};
use axle_hir::{HirBlock, HirExpr, HirExprKind, HirType, LocalId};

use crate::hir_analyses::loop_unroll::scatter_index::{classify, IndexClass};

/// One recognised gather, with everything the rewrite needs.
///
/// Owned rather than borrowed: the rewrite inserts a statement into the very
/// block the search walked, and the three pieces are re-emitted with fresh node
/// ids anyway.
pub(super) struct Gather {
    /// The table being gathered from — `table` in `table[index[j]]`.
    pub(super) base: HirExpr,
    /// The array the index comes out of.
    pub(super) inner: HirExpr,
    /// The affine index into `inner`, shifted by the distance to build the
    /// lookahead.
    pub(super) affine: HirExpr,
    /// The element type of the table — what codegen scales its length by to
    /// weigh the table against the host's last-level cache.
    pub(super) elem: HirType,
}

/// The first gather in `body`, in the order the walk reaches it.
///
/// One per loop. A second over the same table would ask for a line the first
/// already requested, and one over a different table would double the hint
/// traffic for a win nothing has measured.
pub(super) fn find(body: &HirBlock, induction: LocalId) -> Option<Gather> {
    let mut scan = Scan {
        induction,
        found: None,
    };
    walk_hir_block(&mut scan, body);
    scan.found
}

struct Scan {
    induction: LocalId,
    found: Option<Gather>,
}

impl HirVisit for Scan {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if self.found.is_none() {
            self.found = gather_at(expr, self.induction);
        }
        walk_hir_expr(self, expr);
    }
}

/// The gather `expr` is, if it is one.
///
/// The shape is `table[index[j]]` with `j` affine in the loop's induction
/// variable, and each half matters for a different reason. The outer index is
/// **scattered**, which is what makes the load unpredictable and therefore
/// worth anticipating. The inner index is **affine**, which is what makes
/// anticipating it possible: the value at `j + D` is reachable by shifting an
/// expression this pass can re-materialise, where a scattered inner index would
/// have to be run forward to be known.
///
/// `table[v]` for a plain non-induction local is scattered too, and is refused
/// for exactly that reason — there is no `v` at `j + D` to read.
fn gather_at(expr: &HirExpr, induction: LocalId) -> Option<Gather> {
    let HirExprKind::Index(outer) = &expr.kind else {
        return None;
    };
    // Both arrays are named by a bare local, because each is emitted a second
    // time: an expression would be re-evaluated, and may not answer twice.
    if !matches!(outer.receiver.kind, HirExprKind::Local(_)) {
        return None;
    }
    // Scattered — an affine walk is already prefetched by the hardware, so the
    // instruction would cost without buying anything back.
    if classify(&outer.idx, induction) != IndexClass::Scattered {
        return None;
    }

    let HirExprKind::Index(inner) = &outer.idx.kind else {
        return None;
    };
    if !matches!(inner.receiver.kind, HirExprKind::Local(_)) {
        return None;
    }
    if classify(&inner.idx, induction) != IndexClass::Affine {
        return None;
    }

    let elem = outer.receiver.ty.peel_indexable()?;
    let index_elem = inner.receiver.ty.peel_indexable()?;
    // Scalars only. A prefetch reads nothing and so touches no refcount, but an
    // owning element type means the receiver's own indexing carries teardown
    // decisions this pass has no reason to open — and the measured shape is a
    // table of scalars, read through a table of integers.
    if !is_scalar(elem) || !is_integer(index_elem) {
        return None;
    }

    Some(Gather {
        base: (*outer.receiver).clone(),
        inner: (*inner.receiver).clone(),
        affine: (*inner.idx).clone(),
        elem: elem.clone(),
    })
}

/// A plain copy with no owner — nothing a prefetch could disturb.
fn is_scalar(ty: &HirType) -> bool {
    matches!(
        ty,
        HirType::I8
            | HirType::I16
            | HirType::I32
            | HirType::I64
            | HirType::F32
            | HirType::F64
            | HirType::Bool
            | HirType::Char
    )
}

/// The index array holds indices, so its elements are integers.
fn is_integer(ty: &HirType) -> bool {
    matches!(ty, HirType::I8 | HirType::I16 | HirType::I32 | HirType::I64)
}
