//! The two-level fill: `for (o of 0..A) { for (n of 0..B) { buf[o * B + n] = … } }`
//! over a buffer of `A * B` elements.
//!
//! `(o, n) ↦ o * B + n` is a bijection from `[0, A) × [0, B)` onto `[0, A * B)`,
//! so when the inner store runs once per inner iteration, unconditionally, and
//! nothing else touches the buffer, every cell is written exactly once before the
//! nest ends. Each clause below is a way that proof could fail: a stride other
//! than the inner extent overlaps or skips cells, a count other than `A * B`
//! leaves a tail, a diverting body skips a store, a rewritten induction breaks the
//! bijection, and an index type too narrow for the cell count wraps.
//!
//! Extents and the stride are integer literals, which is what a `const` reads as
//! once constants are folded; anything else keeps the zero-fill.

use axle_common::Mutability;
use axle_hir::{
    ArithOp, HirAssignExpr, HirBlock, HirExpr, HirExprKind, HirForPattern, HirLValue, HirStmt,
    HirStmtKind, LocalId, RootBinding,
};

use super::detect::FillTarget;
use super::local_uses::{
    block_can_divert, expr_mutates_binding, expr_references_local, stmt_references_local,
    stmts_mutate_binding,
};
use super::quiet_callees::QuietCallees;

/// A `for (induction of 0..extent) body` with a positive literal extent.
struct CountedAxis<'a> {
    induction: LocalId,
    extent: i128,
    body: &'a HirBlock,
}

impl<'a> CountedAxis<'a> {
    /// The axis `stmt` walks, or `None` for any other statement.
    fn of(stmt: &'a HirStmt) -> Option<Self> {
        let HirStmtKind::ForOf(for_of) = &stmt.kind else {
            return None;
        };
        let HirForPattern::Identifier(induction) = for_of.pattern else {
            return None;
        };
        let HirExprKind::RangeBinary(range) = &for_of.iterable.kind else {
            return None;
        };
        if range.inclusive || range.lo.as_int_literal() != Some(0) {
            return None;
        }
        let extent = range.hi.as_int_literal().filter(|extent| *extent > 0)?;
        Some(Self {
            induction,
            extent,
            body: &for_of.body,
        })
    }

    /// `true` when every iteration runs the whole body once, with the induction
    /// holding the value the range gave it: nothing leaves early and nothing
    /// writes the induction, in a statement or in the tail value.
    fn runs_every_iteration_unchanged(&self) -> bool {
        let induction = RootBinding::Local(self.induction);
        if block_can_divert(self.body) || stmts_mutate_binding(&self.body.stmts, induction) {
            return false;
        }
        self.body
            .result
            .as_ref()
            .is_none_or(|tail| !expr_mutates_binding(tail, induction))
    }
}

/// The row-major layout of the cells: which locals walk it and how far a row is.
struct CellLayout {
    outer: LocalId,
    inner: LocalId,
    /// Cells per row, the inner extent.
    stride: i128,
    /// `outer extent * inner extent`, the buffer's element count.
    cells: i128,
}

impl CellLayout {
    /// `true` when `expr` is `outer * stride + inner` (the sum and the product
    /// in either operand order), computed in a type that holds every cell index.
    fn names_cell(&self, expr: &HirExpr) -> bool {
        let expr = expr.peel_widening_int_casts();
        let HirExprKind::ArithBinary(sum) = &expr.kind else {
            return false;
        };
        if !matches!(sum.op, ArithOp::Add) || !self.holds_every_cell(expr) {
            return false;
        }
        let (lhs, rhs) = (&*sum.lhs, &*sum.rhs);
        (self.is_row_start(lhs) && reads_local(rhs, self.inner))
            || (self.is_row_start(rhs) && reads_local(lhs, self.inner))
    }

    /// `true` when `expr` is `outer * stride`, either operand order.
    fn is_row_start(&self, expr: &HirExpr) -> bool {
        let expr = expr.peel_widening_int_casts();
        let HirExprKind::ArithBinary(product) = &expr.kind else {
            return false;
        };
        if !matches!(product.op, ArithOp::Mul) || !self.holds_every_cell(expr) {
            return false;
        }
        let (lhs, rhs) = (&*product.lhs, &*product.rhs);
        (reads_local(lhs, self.outer) && is_literal(rhs, self.stride))
            || (is_literal(lhs, self.stride) && reads_local(rhs, self.outer))
    }

    /// `true` when `expr`'s integer type represents every index of the buffer, so
    /// neither the product nor the sum wraps.
    fn holds_every_cell(&self, expr: &HirExpr) -> bool {
        let Some(last_cell) = self.cells.checked_sub(1) else {
            return false;
        };
        expr.ty
            .int_kind()
            .is_some_and(|kind| kind.contains(last_cell))
    }
}

/// `true` when `expr` reads `local`, through casts that keep its value.
fn reads_local(expr: &HirExpr, local: LocalId) -> bool {
    matches!(expr.peel_widening_int_casts().kind, HirExprKind::Local(id) if id == local)
}

/// `true` when `expr` is the integer literal `value`, through the same casts.
fn is_literal(expr: &HirExpr, value: i128) -> bool {
    expr.peel_widening_int_casts().as_int_literal() == Some(value)
}

/// `true` when `stmt` is the two-level fill of `array`: an outer counted loop
/// whose one statement touching the buffer is an inner counted loop storing every
/// cell of the buffer once.
pub(super) fn nest_writes_all(stmt: &HirStmt, array: FillTarget, quiet: &QuietCallees) -> bool {
    let FillTarget { local, count } = array;
    let Some(total) = count.literal() else {
        return false;
    };
    let Some(outer) = CountedAxis::of(stmt) else {
        return false;
    };
    if !outer.runs_every_iteration_unchanged() {
        return false;
    }
    if let Some(tail) = &outer.body.result {
        if expr_references_local(tail, local) {
            return false;
        }
    }
    // The inner loop is the only statement of the outer body to name the buffer.
    let mut touching = outer
        .body
        .stmts
        .iter()
        .filter(|candidate| stmt_references_local(candidate, local));
    let (Some(inner_stmt), None) = (touching.next(), touching.next()) else {
        return false;
    };
    let Some(inner) = CountedAxis::of(inner_stmt) else {
        return false;
    };
    let Some(cells) = outer.extent.checked_mul(inner.extent) else {
        return false;
    };
    if cells != total || outer.induction == inner.induction {
        return false;
    }
    if !inner.runs_every_iteration_unchanged() {
        return false;
    }
    let layout = CellLayout {
        outer: outer.induction,
        inner: inner.induction,
        stride: inner.extent,
        cells,
    };
    stores_each_cell_once(&inner, &layout, local, quiet)
}

/// `true` when the inner body holds exactly one top-level `local[cell] = rhs` —
/// `cell` being the row-major index, spelled out or read from an immutable alias
/// declared in the same body — over a read-only `rhs` that never reads `local`,
/// and no other statement touches `local`.
fn stores_each_cell_once(
    inner: &CountedAxis<'_>,
    layout: &CellLayout,
    local: LocalId,
    quiet: &QuietCallees,
) -> bool {
    if let Some(tail) = &inner.body.result {
        if expr_references_local(tail, local) {
            return false;
        }
    }
    let mut aliases: Vec<LocalId> = Vec::new();
    let mut stores = 0usize;
    for stmt in &inner.body.stmts {
        match store_into(stmt, local) {
            Some(store) => {
                let reads_alias = matches!(
                    store.index.peel_widening_int_casts().kind,
                    HirExprKind::Local(read) if aliases.contains(&read)
                );
                let names_cell = reads_alias || layout.names_cell(store.index);
                if !names_cell || expr_references_local(store.value, local) {
                    return false;
                }
                if !store
                    .value
                    .is_read_only_but_for_quiet_calls(&|callee| quiet.holds(callee))
                {
                    return false;
                }
                stores += 1;
            }
            None => {
                if stmt_references_local(stmt, local) {
                    return false;
                }
                if let Some(alias) = cell_alias(stmt, layout) {
                    aliases.push(alias);
                }
            }
        }
    }
    stores == 1
}

/// The two sides of a statement `local[index] = value;`.
struct IndexedStore<'a> {
    index: &'a HirExpr,
    value: &'a HirExpr,
}

/// `stmt` read as a store through `local[index]`, or `None` for any other shape.
fn store_into(stmt: &HirStmt, local: LocalId) -> Option<IndexedStore<'_>> {
    let HirStmtKind::Expression(expr) = &stmt.kind else {
        return None;
    };
    let HirExprKind::Assign(HirAssignExpr { target, value }) = &expr.kind else {
        return None;
    };
    let HirLValue::Index { receiver, idx, .. } = target else {
        return None;
    };
    match receiver.kind {
        HirExprKind::Local(receiver_local) if receiver_local == local => {
            Some(IndexedStore { index: idx, value })
        }
        _ => None,
    }
}

/// The local `stmt` declares when it is `let alias = outer * stride + inner;`
/// over an immutable binding, so every later read of it is that cell index.
fn cell_alias(stmt: &HirStmt, layout: &CellLayout) -> Option<LocalId> {
    let HirStmtKind::VariableDecl(decl) = &stmt.kind else {
        return None;
    };
    if !matches!(decl.mutability, Mutability::Immutable) {
        return None;
    }
    let init = decl.init.as_ref()?;
    layout.names_cell(init).then_some(decl.local)
}
