//! The definition scan: for every local a body assigns, the expressions that
//! define it, the in-place steps it takes, and whether some write excludes it.
//!
//! Entry: a body, scanned statement by statement. Exit: a [`DefScan`] the
//! fixpoint in [`super`] reads; it proves nothing itself. A write it cannot
//! model (an address-of, a decrement, a non-`+=` compound) excludes the local,
//! and so does a value with no interval of its own (a call, a field, a cast), so
//! an unproven index keeps its bounds check.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::LocalId;
use axle_hir_core::ops::{ArithOp, CompoundOp, IncDecOp};

use axle_hir::expr::{HirExpr, HirExprKind, HirLValue};
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};

use axle_sema_facts::int::ty_range::int_type_range;

use super::{Induction, NonnegPremise};
use crate::hir_analyses::bounds::relational::dataflow::guarded_steps::GuardedSteps;
use crate::hir_analyses::nonneg_facts::literal_proves_nonneg;

/// Per-local defining expressions, the in-place steps, and the exclusion set (a
/// write that cannot preserve non-negativity — an address-of, a decrement, a
/// non-`+=` compound).
pub(super) struct DefScan {
    pub(super) defs: HashMap<LocalId, Vec<HirExpr>>,
    /// The largest non-negative literal each local is stepped by in place
    /// (`+= c`, `++`). Whether the step can wrap depends on the local's starts,
    /// which the fixpoint knows and the scan does not.
    pub(super) steps: HashMap<LocalId, i128>,
    pub(super) excluded: HashSet<LocalId>,
    /// The declared type of each integer local the scan met a declaration for:
    /// the width that decides whether an increment can wrap. A local without one
    /// (a parameter written in the body) has no width to judge by.
    pub(super) types: HashMap<LocalId, axle_hir_core::ty::HirType>,
    /// The increments a loop header keeps from wrapping: they define nothing and
    /// exclude nothing, whatever the counter's width.
    pub(super) guarded: GuardedSteps,
}

impl DefScan {
    /// Whether [`NonnegPremise::interval_of`] can read an interval off `value`.
    /// A shape missing here costs a proof, never a wrong one.
    fn may_be_bounded(value: &HirExpr) -> bool {
        matches!(
            value.kind,
            HirExprKind::IntLiteral(_)
                | HirExprKind::ArrayLen(_)
                | HirExprKind::Local(_)
                | HirExprKind::ArithBinary(_)
                | HirExprKind::BitBinary(_)
        )
    }

    /// Records `value` as a definition of `local`. One definition that proves
    /// nothing excludes the local, whatever the others say, so only the values
    /// the fixpoint can judge are kept.
    fn define(&mut self, local: LocalId, value: &HirExpr) {
        if self.excluded.contains(&local) {
            return;
        }
        if !Self::may_be_bounded(value) {
            self.excluded.insert(local);
            return;
        }
        self.defs.entry(local).or_default().push(value.clone());
    }

    /// The locals the fixpoint has to judge: defined, and excluded by no write.
    pub(super) fn candidates(&self) -> Vec<u32> {
        self.defs
            .keys()
            .filter(|local| !self.excluded.contains(local))
            .map(|local| local.0)
            .collect()
    }

    /// Whether the in-place steps of `induction`'s local keep it `≥ 0`: none,
    /// or a declared width with room for its largest step above its starts.
    pub(super) fn steps_cannot_wrap(&self, premise: NonnegPremise, induction: Induction) -> bool {
        let Some(&step) = self.steps.get(&induction.local) else {
            return true;
        };
        self.types
            .get(&induction.local)
            .is_some_and(|ty| premise.step_cannot_wrap(ty, step, induction.start_ceiling))
    }

    /// Records `local += step`, keeping the largest step seen.
    fn note_step(&mut self, local: LocalId, step: i128) {
        let largest = self.steps.entry(local).or_insert(step);
        *largest = (*largest).max(step);
    }
}

impl HirVisit for DefScan {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(d) = &stmt.kind {
            if int_type_range(&d.ty).is_some() {
                self.types.insert(d.local, d.ty.clone());
            }
            match d.init.as_ref() {
                Some(init) => self.define(d.local, init),
                // An uninitialised local has an unknown first value.
                None => {
                    self.excluded.insert(d.local);
                }
            }
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if self.guarded.guards(expr) {
            walk_hir_expr(self, expr);
            return;
        }
        match &expr.kind {
            HirExprKind::Assign(a) => {
                if let HirLValue::Local(l) = &a.target {
                    self.define(*l, &a.value);
                }
            }
            HirExprKind::Compound(c) => {
                if let HirLValue::Local(l) = &c.target {
                    // `l += k` (k a non-negative literal) is a step the fixpoint
                    // judges against `l`'s starts; every other compound may cross zero.
                    let step = match c.op {
                        CompoundOp::Arith(ArithOp::Add) => literal_proves_nonneg(&c.value),
                        _ => None,
                    };
                    match step {
                        Some(step) => self.note_step(*l, step),
                        None => {
                            self.excluded.insert(*l);
                        }
                    }
                }
            }
            HirExprKind::IncDec(d) => {
                if let HirLValue::Local(l) = &d.target {
                    match d.op {
                        IncDecOp::PreInc | IncDecOp::PostInc => self.note_step(*l, 1),
                        IncDecOp::PreDec | IncDecOp::PostDec => {
                            self.excluded.insert(*l);
                        }
                    }
                }
            }
            HirExprKind::AddrOf(inner) => {
                if let HirExprKind::Local(l) = &inner.kind {
                    self.excluded.insert(*l);
                }
            }
            HirExprKind::IntLiteral(_)
            | HirExprKind::Local(_)
            | HirExprKind::ArrayLen(_)
            | HirExprKind::ArithBinary(_)
            | HirExprKind::BitBinary(_)
            | HirExprKind::LayoutQuery(_)
            | HirExprKind::FloatLiteral(_)
            | HirExprKind::BoolLiteral(_)
            | HirExprKind::CharLiteral(_)
            | HirExprKind::StringLiteral(_)
            | HirExprKind::NullLiteral
            | HirExprKind::Param(_)
            | HirExprKind::Global(_)
            | HirExprKind::Field(_)
            | HirExprKind::SafeField(_)
            | HirExprKind::Index(_)
            | HirExprKind::ScopedPath { .. }
            | HirExprKind::EnumCtor { .. }
            | HirExprKind::SelfExpr
            | HirExprKind::CmpBinary(_)
            | HirExprKind::LogicBinary(_)
            | HirExprKind::RangeBinary(_)
            | HirExprKind::StringConcat { .. }
            | HirExprKind::Unary(_)
            | HirExprKind::Call(_)
            | HirExprKind::StackAlloc(_)
            | HirExprKind::ArenaAlloc(_)
            | HirExprKind::HeapAlloc(_)
            | HirExprKind::SharedAlloc(_)
            | HirExprKind::NewArray(_)
            | HirExprKind::StructInit(_)
            | HirExprKind::ArrayInit(_)
            | HirExprKind::HeapArrayInit { .. }
            | HirExprKind::ArrayRepeat { .. }
            | HirExprKind::ArrayConcat { .. }
            | HirExprKind::TupleInit(_)
            | HirExprKind::TupleAccess { .. }
            | HirExprKind::Block(_)
            | HirExprKind::Ternary(_)
            | HirExprKind::Match(_)
            | HirExprKind::MatchType(_)
            | HirExprKind::NullCoalesce(_)
            | HirExprKind::Deref(_)
            | HirExprKind::RefcountInc { .. }
            | HirExprKind::RefcountDec { .. }
            | HirExprKind::ShareOwned(_)
            | HirExprKind::TryUnwrapShared(_)
            | HirExprKind::Downgrade(_)
            | HirExprKind::UpgradeWeak(_)
            | HirExprKind::WeakDec(_)
            | HirExprKind::Cast(_)
            | HirExprKind::TypeCheck(_)
            | HirExprKind::Spawn(_)
            | HirExprKind::Await(_)
            | HirExprKind::HandleIsDone(_)
            | HirExprKind::HandleIsAlive(_)
            | HirExprKind::AwaitTimeout(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::JoinCreate(_)
            | HirExprKind::FnValue(_)
            | HirExprKind::Closure(_)
            | HirExprKind::EnvCapture(_)
            | HirExprKind::Prefetch(_)
            | HirExprKind::Error => {}
        }
        walk_hir_expr(self, expr);
    }
}
