//! Opening a `match`: one that picks the arm and binds its names, then the arm.
//!
//! ```text
//! let x = match v {           let x;
//!     Got::Some(n) => a,      let __ch = match v {
//!     _ => b,                     Got::Some(n') => { n = n'; 0 },
//! };                              _ => { x = b; 1 },
//!                             };
//!                             if (__ch == 0) { x = a; }
//! ```
//!
//! An arm that does not wait (`b`) runs where it is picked. The names of one that
//! waits are copied out of the pattern, which binds twins of them: a pattern's
//! own names live in one resume, and the arm may outlive it.
//!
//! The scrutinee is evaluated once, by the first `match`, which also takes out of
//! it the payload a name owns. A scrutinee the source releases is released after
//! the whole statement, so it is alive until the arm's end.

use std::collections::HashMap;

use axle_diagnostics::Span;
use axle_hir_core::ids::LocalId;
use axle_hir_core::naming::machine_choice_temp_name;
use axle_hir_core::ops::CmpOp;
use axle_hir_core::ty::{HirType, ScalarSignedness};

use axle_hir::build::NodeBuilder;
use axle_hir::expr::{HirCmpBinary, HirExpr, HirExprKind, HirLValue, HirMatch, HirMatchArm};
use axle_hir::program::{HirFunction, HirLocal};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr_mut, walk_hir_lvalue_mut, HirVisitMut};

use super::{Choices, Slot, Yield};
use crate::hir_passes::concurrency::machine_lowering::waits::extract::only_if;

/// The names the `match` arms of one body bind, as the body lists them.
pub(in super::super) struct ArmBinders {
    locals: HashMap<LocalId, HirLocal>,
}

impl ArmBinders {
    pub(in super::super) fn of(f: &HirFunction) -> Self {
        let bound = f.body.locals_bound_by_patterns();
        let locals = f
            .locals
            .iter()
            .filter(|local| bound.contains(&local.id))
            .map(|local| (local.id, local.clone()))
            .collect();
        Self { locals }
    }

    fn named(&self, binder: LocalId) -> &HirLocal {
        self.locals
            .get(&binder)
            .expect("the name an arm binds is listed among its function's locals")
    }
}

/// An arm that waits, run once the `match` that picked it is over.
struct PickedArm {
    index: usize,
    body: HirBlock,
}

impl Choices<'_> {
    pub(super) fn open_match(&mut self, matched: HirMatch, into: &Yield, span: Span) {
        let mut picking = Vec::with_capacity(matched.arms.len());
        let mut picked_arms = Vec::new();
        for (index, arm) in matched.arms.into_iter().enumerate() {
            match arm.body.holds_an_await() {
                true => {
                    let (arm, body) = self.split_arm(arm, index, into);
                    picking.push(arm);
                    picked_arms.push(PickedArm { index, body });
                }
                false => picking.push(self.run_when_picked(arm, index, into)),
            }
        }

        let pick = HirExprKind::Match(HirMatch {
            scrutinee: matched.scrutinee,
            arms: picking,
        });
        let pick = self.build_expr(span, HirType::I32, pick);
        let picked = self.name(pick, machine_choice_temp_name, span);
        for PickedArm { index, body } in picked_arms {
            let is_it = self.is_picked(&picked, index, span);
            self.out.push(only_if(is_it, body.stmts, span));
        }
    }

    /// `pattern => { …value handed over…; index }`
    fn run_when_picked(&mut self, arm: HirMatchArm, index: usize, into: &Yield) -> HirMatchArm {
        let run = self.deliver(arm.body, into);
        HirMatchArm {
            body: self.answering(index, run, arm.span),
            ..arm
        }
    }

    /// The arm that only binds its names, and the statements it runs once picked.
    fn split_arm(
        &mut self,
        mut arm: HirMatchArm,
        index: usize,
        into: &Yield,
    ) -> (HirMatchArm, HirBlock) {
        let binders = self.binders;
        let mut twins = HashMap::new();
        let mut copies = Vec::new();
        for binder in arm.pattern.bound_locals() {
            let local = binders.named(binder);
            let twin = self.minter.fresh_binder_for(local);
            twins.insert(binder, twin);
            copies.push(self.copy_out(twin, local, arm.span));
        }

        arm.pattern.rename_bound_locals(&twins);
        if let Some(guard) = &mut arm.guard {
            Renamed { twins: &twins }.visit_expr(guard);
        }
        let run = self.branch(arm.body, into, arm.span);
        let picking = HirMatchArm {
            body: self.answering(index, copies, arm.span),
            pattern: arm.pattern,
            guard: arm.guard,
            span: arm.span,
        };
        (picking, run)
    }

    /// `binder = twin;`
    fn copy_out(&mut self, twin: LocalId, binder: &HirLocal, span: Span) -> HirStmt {
        let bound = self.build_expr(span, binder.ty.clone(), HirExprKind::Local(twin));
        let slot = Slot {
            local: binder.id,
            ty: binder.ty.clone(),
        };
        let copy = self.store(bound, &slot, span);
        HirStmt::new(HirStmtKind::Expression(copy), span)
    }

    /// `{ stmts; index }`
    fn answering(&mut self, index: usize, stmts: Vec<HirStmt>, span: Span) -> HirExpr {
        let index = self.arm_index(index, span);
        let block = HirBlock::with_result(stmts, index, span);
        self.build_expr(span, HirType::I32, HirExprKind::Block(Box::new(block)))
    }

    fn is_picked(&mut self, picked: &Slot, index: usize, span: Span) -> HirExpr {
        let picked = self.read(picked, span);
        let index = self.arm_index(index, span);
        let test = HirCmpBinary {
            op: CmpOp::Eq,
            lhs: Box::new(picked),
            rhs: Box::new(index),
            unified_ty: HirType::I32,
            signedness: ScalarSignedness::default(),
        };
        self.build_expr(span, HirType::Bool, HirExprKind::CmpBinary(test))
    }

    fn arm_index(&mut self, index: usize, span: Span) -> HirExpr {
        self.build_expr(span, HirType::I32, HirExprKind::IntLiteral(index as i128))
    }
}

/// Reads and writes the twins in place of the names they stand for.
struct Renamed<'a> {
    twins: &'a HashMap<LocalId, LocalId>,
}

impl HirVisitMut for Renamed<'_> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        if let HirExprKind::Local(local) = &mut expr.kind {
            *local = self.twins.get(local).copied().unwrap_or(*local);
        }
        walk_hir_expr_mut(self, expr);
    }

    fn visit_lvalue(&mut self, target: &mut HirLValue) {
        if let HirLValue::Local(local) = target {
            *local = self.twins.get(local).copied().unwrap_or(*local);
        }
        walk_hir_lvalue_mut(self, target);
    }
}
