//! Naming an owed value where it stands, for what no declaration ahead of the
//! statement can hold.
//!
//! `c ? f(make()) : 0` becomes `c ? { let t = make(); f(t) } : 0`. The block runs
//! when the value does and in its place, so it is the answer for:
//!
//! - a side that may not run (`&&`, `||`, `??`, `?:`, a `match` arm);
//! - an operand behind one that pins the order;
//! - a shape whose operand order [`super::operands`] does not model.
//!
//! Entry: a value no lift ahead of the statement reaches. Exit: the same value,
//! or a block that names what it owes and yields it.

use std::mem;

use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirExpr, HirExprKind, HirMatch};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};

use super::Binder;

impl Binder<'_> {
    /// Name what `value` owes in a block that stands for it, so the names are
    /// made where the value is computed: `d += { let node = make(d = 5); mix(node) }`.
    pub(super) fn name_inside(&mut self, value: &mut HirExpr) {
        let names = self.lift_operand(value);
        if !names.is_empty() {
            self.yield_after(names, value);
        }
    }

    /// Put a block in the place of `value`: it runs `stmts`, then yields what
    /// `value` was.
    pub(super) fn yield_after(&mut self, stmts: Vec<HirStmt>, value: &mut HirExpr) {
        let (span, ty) = (value.span, value.ty.clone());
        let block = HirExprKind::Block(Box::new(HirBlock::new(stmts, span)));
        let computed = mem::replace(value, HirExpr::new(self.ids.fresh(), span, ty, block));
        if let HirExprKind::Block(block) = &mut value.kind {
            Self::end_with(block, computed);
        }
    }

    /// Make `value` what `block` yields. A `Unit` one is its last statement:
    /// there is nothing to yield.
    pub(super) fn end_with(block: &mut HirBlock, value: HirExpr) {
        match value.ty == HirType::Unit {
            true => {
                let span = value.span;
                block
                    .stmts
                    .push(HirStmt::new(HirStmtKind::Expression(value), span));
            }
            false => block.result = Some(Box::new(value)),
        }
    }

    /// Name what each operand of `expr` owes where that operand stands.
    pub(super) fn name_inside_operands(&mut self, expr: &mut HirExpr) {
        walk_hir_expr_mut(&mut InPlace { binder: self }, expr);
    }

    /// Lift what the scrutinee owes, which always runs, and name in place what
    /// each guard and each arm owes: only one path runs.
    pub(super) fn lift_match(&mut self, choice: &mut HirMatch) -> Vec<HirStmt> {
        let names = self.lift_operand(&mut choice.scrutinee);
        for arm in &mut choice.arms {
            if let Some(guard) = &mut arm.guard {
                self.name_inside(guard);
            }
            self.name_inside(&mut arm.body);
        }
        names
    }
}

/// Names what each expression a walk hands it owes, in place.
struct InPlace<'w, 'a> {
    binder: &'w mut Binder<'a>,
}

impl HirVisitMut for InPlace<'_, '_> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        self.binder.name_inside(expr);
    }
}
