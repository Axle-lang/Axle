//! What each position does with a part of a candidate ([`super::parts`]): look at it,
//! or let it go where the walk cannot follow.
//!
//! ```text
//!  visit_expr   the value goes on      a part disqualifies its array
//!       │
//!       ├──► visit_operands            one row per kind of expression
//!       │         ▲
//!  look_at      the value is dropped   a part is left where it is
//! ```
//!
//! Entry: one expression the walk is visiting. Exit: its operands visited, each in the
//! position it stands in.

use axle_hir_core::ids::LocalId;
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirCallExpr, HirExpr, HirExprKind, HirLValue, HirMatch};
use axle_hir::stmt::HirForOfStmt;
use axle_hir::visitor::{walk_hir_expr, walk_hir_match_arm, HirVisit};

use crate::hir_passes::memory::drop_insertion::elements::unrowed_kinds::expr_kinds_without_row;

use super::super::lent_array_params::CallRuns;
use super::Disqualifier;

impl Disqualifier<'_> {
    /// Visit `value` where it is used and dropped: nobody is handed the object it
    /// names, so only what runs to reach it is examined (`a[b[0]].item`).
    pub(super) fn look_at(&mut self, value: &HirExpr) {
        self.visit_ahead_of_name(value);
        let value = value.peel_transparent();
        if let Some((_, idx)) = self.element_read(value) {
            self.visit_expr(idx);
            return;
        }
        if self.arrays_of_part_name(value).is_some() {
            return;
        }
        match self.bare_candidate(value) {
            Some(array) => self.disqualify([array]),
            None => self.visit_operands(value),
        }
    }

    /// Visit what `expr` reads, in the position `expr` puts it.
    pub(super) fn visit_operands(&mut self, expr: &HirExpr) {
        if let HirExprKind::Spawn(launch) = &expr.kind {
            return self.visit_launched(&launch.call);
        }
        if let Some(handle) = expr.waited_handle().filter(|handle| self.is_a_part(handle)) {
            return self.visit_wait(expr, handle);
        }
        match &expr.kind {
            // `arr.length` reads the header, never a slot.
            HirExprKind::ArrayLen(read) if self.bare_candidate(&read.receiver).is_some() => {
                self.visit_ahead_of_name(&read.receiver);
            }
            HirExprKind::ArrayLen(read) if self.is_a_part(&read.receiver) => {
                self.look_at(&read.receiver);
            }
            HirExprKind::Index(read) if self.is_a_part(&read.receiver) => {
                self.look_at(&read.receiver);
                self.visit_expr(&read.idx);
            }
            HirExprKind::Field(read) | HirExprKind::SafeField(read) => {
                self.look_at(&read.receiver);
            }
            HirExprKind::CmpBinary(compared) => {
                self.look_at(&compared.lhs);
                self.look_at(&compared.rhs);
            }
            HirExprKind::Match(asked) if self.is_a_part(&asked.scrutinee) => {
                self.visit_match_on_a_part(asked);
            }
            HirExprKind::Call(call) => self.visit_call(call, CallRuns::ToItsEnd),
            HirExprKind::Assign(store) => self.visit_store_used_as_a_value(expr, store),
            HirExprKind::Compound(update) => self.visit_compound_store(expr, update),
            expr_kinds_without_row!() => walk_hir_expr(self, expr),
        }
    }

    /// An argument the callee keeps nothing of is looked at, a method's receiver
    /// (`arr[i].play()`) being argument 0. What the result may name is judged where
    /// the result goes.
    fn visit_call(&mut self, call: &HirCallExpr, runs: CallRuns) {
        for (position, arg) in call.args.iter().enumerate() {
            if self.takes_over(call, position) || self.lends_the_whole_array(call, position, runs) {
                self.visit_ahead_of_name(arg);
                continue;
            }
            // Who keeps a pointer is known of every callee, who keeps the number of a
            // task is not.
            let may_keep =
                self.callees.retains_arg(&call.target, position) || arg.ty.is_future_handle();
            match may_keep || !self.is_a_part(arg) {
                true => self.visit_expr(arg),
                false => self.look_at(arg),
            }
        }
    }

    /// `await arr[i]`, `arr[i].timeout(ms)`: the task in the slot is asked, and stays
    /// the array's to give up when it was not taken.
    fn visit_wait(&mut self, wait: &HirExpr, handle: &HirExpr) {
        self.look_at(handle);
        if let HirExprKind::AwaitTimeout(timed) = &wait.kind {
            self.visit_expr(&timed.deadline);
        }
    }

    /// Visit the call a launch hands to a task. Its result goes to the handle, which this
    /// walk does not follow.
    fn visit_launched(&mut self, launched: &HirExpr) {
        self.disqualify(self.arrays_behind(launched));
        if let HirExprKind::Call(call) = &launched.kind {
            self.visit_call(call, CallRuns::InATask);
        } else {
            walk_hir_expr(self, launched);
        }
    }

    /// `match arr[i].slot { Slot::Full(n) => … }` looks at what it is asked about, and
    /// each `n` becomes a second name for something inside the element.
    fn visit_match_on_a_part(&mut self, asked: &HirMatch) {
        let arrays = self.arrays_behind(&asked.scrutinee);
        for binder in asked.arms.iter().flat_map(|arm| arm.pattern.bound_locals()) {
            if self.is_declared_as_an_object(binder) {
                self.part_names.insert(binder, arrays.clone());
            }
        }
        self.look_at(&asked.scrutinee);
        for arm in &asked.arms {
            walk_hir_match_arm(self, arm);
        }
    }

    fn is_declared_as_an_object(&self, binder: LocalId) -> bool {
        let declared = self.function.local(binder);
        declared.is_some_and(|local| self.callees.facts.names_an_object(&local.ty))
    }

    /// `true` when `each` walks a buffer of numbers inside an element
    /// (`for m of arr[i].marks`), which it reads where it lies.
    pub(super) fn walks_numbers_of_a_part(&self, each: &HirForOfStmt) -> bool {
        let element = each.iterable.ty.array_element();
        element.is_some_and(HirType::is_primitive_or_void) && self.is_a_part(&each.iterable)
    }

    /// `true` when `target` lies inside an element that stays in its slot, whose
    /// operands are then visited: `arr[i].f = v`, `arr[i].item.f = v`, and
    /// `arr[i][j] = v` for a scalar.
    ///
    /// What the field held is that store's own question. An object stored into an inner
    /// buffer is somebody's the walk does not follow, so that target is refused.
    pub(super) fn writes_inside_a_part(&mut self, target: &HirLValue) -> bool {
        match target {
            HirLValue::Field { receiver, .. } if self.is_a_part(receiver) => {
                self.look_at(receiver);
                true
            }
            HirLValue::Index { receiver, idx, .. }
                if self.is_a_part(receiver) && target.scalar_write_into_buffer().is_some() =>
            {
                self.look_at(receiver);
                self.visit_expr(idx);
                true
            }
            HirLValue::Field { .. }
            | HirLValue::Index { .. }
            | HirLValue::Local(_)
            | HirLValue::Param(_)
            | HirLValue::Deref(_)
            | HirLValue::Error => false,
        }
    }
}
