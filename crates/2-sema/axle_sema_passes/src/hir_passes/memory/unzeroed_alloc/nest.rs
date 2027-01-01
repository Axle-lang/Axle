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
//! The matcher reads literal extents and a literal stride; a `const` matches
//! once constant folding has made it a literal, and any other extent keeps the
//! zero-fill.

use axle_hir_core::ids::LocalId;
use axle_hir_core::ops::ArithOp;

use axle_hir::expr::{Binding, HirExpr, HirExprKind};
use axle_hir::stmt::{HirBlock, HirForPattern, HirStmt, HirStmtKind};

use super::local_uses;
use super::quiet_callees::QuietCallees;
use super::store::StoreIndexRule;
use super::target::FillTarget;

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

    /// The one statement of the body that names `buffer`, or `None` when none
    /// or several do.
    fn only_statement_naming(&self, buffer: LocalId) -> Option<&'a HirStmt> {
        let mut naming = self
            .body
            .stmts
            .iter()
            .filter(|stmt| stmt.mentions_local(buffer));
        match (naming.next(), naming.next()) {
            (Some(only), None) => Some(only),
            (Some(_), Some(_)) | (None, _) => None,
        }
    }

    /// `true` when the body's tail value names `buffer`.
    fn tail_names(&self, buffer: LocalId) -> bool {
        match &self.body.result {
            Some(tail) => tail.mentions_local(buffer),
            None => false,
        }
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
        let reads_inner =
            |operand: &HirExpr| operand.peel_widening_int_casts().is_local(self.inner);
        let (lhs, rhs) = (&*sum.lhs, &*sum.rhs);
        (self.is_row_start(lhs) && reads_inner(rhs)) || (self.is_row_start(rhs) && reads_inner(lhs))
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
        let reads_outer =
            |operand: &HirExpr| operand.peel_widening_int_casts().is_local(self.outer);
        let is_stride = |operand: &HirExpr| {
            operand.peel_widening_int_casts().as_int_literal() == Some(self.stride)
        };
        let (lhs, rhs) = (&*product.lhs, &*product.rhs);
        (reads_outer(lhs) && is_stride(rhs)) || (is_stride(lhs) && reads_outer(rhs))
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

    /// The local `stmt` declares when it is `let alias = outer * stride + inner;`
    /// and nothing in `body` writes it or takes its address, so every later read of it is
    /// that cell index.
    fn cell_alias_declared_by(&self, stmt: &HirStmt, body: &HirBlock) -> Option<LocalId> {
        let HirStmtKind::VariableDecl(decl) = &stmt.kind else {
            return None;
        };
        if local_uses::block_mutates_binding(body, Binding::Local(decl.local)) {
            return None;
        }
        let init = decl.init.as_ref()?;
        self.names_cell(init).then_some(decl.local)
    }
}

/// The two-level rule: the store writes one cell of the layout, its index
/// spelled out or read from an alias the body declared before the store and never
/// writes.
struct CellIndex<'l> {
    layout: &'l CellLayout,
    body: &'l HirBlock,
    aliases: Vec<LocalId>,
}

impl StoreIndexRule for CellIndex<'_> {
    fn accepts(&self, index: &HirExpr) -> bool {
        let peeled = index.peel_widening_int_casts();
        let through_alias = self.aliases.iter().any(|alias| peeled.is_local(*alias));
        through_alias || self.layout.names_cell(index)
    }

    fn note_unrelated(&mut self, stmt: &HirStmt) {
        if let Some(alias) = self.layout.cell_alias_declared_by(stmt, self.body) {
            self.aliases.push(alias);
        }
    }
}

impl FillTarget {
    /// `true` when `stmt` is the two-level fill of this buffer: an outer counted
    /// loop whose one statement touching the buffer is an inner counted loop
    /// storing every cell once.
    pub(super) fn is_filled_by_nest(self, stmt: &HirStmt, quiet: &QuietCallees) -> bool {
        let FillTarget {
            local: buffer,
            count,
        } = self;
        let Some(cells) = count.literal() else {
            return false;
        };
        let Some(outer) = CountedAxis::of(stmt) else {
            return false;
        };
        let runs_every_iteration = |axis: &CountedAxis<'_>| {
            local_uses::block_runs_every_iteration_unchanged(axis.body, axis.induction)
        };
        if !runs_every_iteration(&outer) || outer.tail_names(buffer) {
            return false;
        }
        let Some(inner) = outer
            .only_statement_naming(buffer)
            .and_then(CountedAxis::of)
        else {
            return false;
        };
        let covers_every_cell = outer.extent.checked_mul(inner.extent) == Some(cells);
        let distinct_inductions = outer.induction != inner.induction;
        if !covers_every_cell || !distinct_inductions || !runs_every_iteration(&inner) {
            return false;
        }
        if inner.tail_names(buffer) {
            return false;
        }
        let layout = CellLayout {
            outer: outer.induction,
            inner: inner.induction,
            stride: inner.extent,
            cells,
        };
        let mut rule = CellIndex {
            layout: &layout,
            body: inner.body,
            aliases: Vec::new(),
        };
        self.is_stored_once_by(&inner.body.stmts, &mut rule, quiet)
    }
}
