//! What one body says of the objects in array fields: who comes to hold them, and which it
//! gives away.
//!
//! Entry: the body as it was lowered, with the position of each of its values. Exit: its
//! facts added to the [`ObjectFlow`] of the program.

use std::collections::HashSet;

use axle_hir_core::ids::{FunctionId, HirNodeId};
use axle_hir_core::verdict::DepartureKind;

use axle_hir::expr::{Binding, HirCallExpr, HirExpr, HirExprKind, HirLValue};
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::stmt::{HirForPattern, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};

use axle_sema_facts::call::resolve::ALLOC_SELF_OFFSET;

use super::flow::{FieldRead, Gift, Holder, ObjectFlow, Owner, Receiver, Source};
use crate::hir_passes::memory::drop_insertion::bindings::call_moves::CallMoves;
use crate::hir_passes::memory::drop_insertion::bindings::value_positions::{
    ValuePosition, ValuePositions,
};
use crate::hir_passes::memory::drop_insertion::program::callee_returns::CalleeReturns;

/// One body's walk: what each of its holders may hold, and what it gives away.
pub(super) struct Scan<'a> {
    pub(super) program: &'a HirProgram,
    pub(super) callees: CalleeReturns<'a>,
    pub(super) calls: CallMoves<'a>,
    pub(super) function: &'a HirFunction,
    pub(super) positions: ValuePositions,
    /// The values an array store or a refill already placed.
    pub(super) settled: HashSet<HirNodeId>,
    pub(super) flow: &'a mut ObjectFlow,
}

impl HirVisit for Scan<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::ForOf(each) = &stmt.kind {
            self.bind_elements(&each.pattern, &each.iterable);
        }
        if let HirStmtKind::Throw(throw) = &stmt.kind {
            self.give(&throw.value);
        }
        if let HirStmtKind::SuperCall(call) = &stmt.kind {
            if let Some(constructor) = call.base_ctor {
                self.pass_arguments(constructor, &call.args, ALLOC_SELF_OFFSET);
            }
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Call(call) = &expr.kind {
            self.pass_to_callees(call);
            self.settle_lent_arguments(expr, call);
        }
        let constructor = expr.allocation_ctor_fid();
        if let (Some(constructor), Some(args)) = (constructor, expr.allocation_args()) {
            self.pass_arguments(constructor, args, ALLOC_SELF_OFFSET);
        }
        self.settle_element_store(expr);
        self.settle_refill(expr);
        if !self.settled.contains(&expr.id) {
            self.place(expr);
        }
        walk_hir_expr(self, expr);
    }
}

impl Scan<'_> {
    /// Relate `value` to whoever holds it from there on.
    fn place(&mut self, value: &HirExpr) {
        match self.positions.at(value.id) {
            Some(ValuePosition::Local(local)) => {
                let name = self.name(Binding::Local(*local));
                self.hold(name, value);
            }
            Some(ValuePosition::Departs(DepartureKind::HandedOn)) => {
                self.hold(Holder::Result(self.function.id), value);
            }
            // The slot is emptied where its object is released.
            Some(ValuePosition::Departs(DepartureKind::Dropped))
                if matches!(value.peel_transparent().kind, HirExprKind::Index(_)) => {}
            Some(ValuePosition::Departs(_)) => self.give(value),
            None => {}
        }
    }

    /// `holder` is `value` from there on, and its slots are the slots of `value`.
    fn hold(&mut self, holder: Holder, value: &HirExpr) {
        let objects = self.read_from(value);
        self.flow.sources.record(Source::Value(holder), objects);
        let slots = self.slots_of(value);
        self.flow.sources.record(Source::SlotOf(holder), slots);
    }

    /// `value` gets another owner.
    fn give(&mut self, value: &HirExpr) {
        let read_from = self.read_from(value);
        self.push_gift(value, read_from, Receiver::Other);
    }

    /// The body of a collection gives nothing away: it moves its elements between its own
    /// slots, and hands one out by the contract its call sites are held to.
    fn push_gift(&mut self, value: &HirExpr, read_from: Vec<Source>, receiver: Receiver) {
        if self.function.carried_body || read_from.is_empty() {
            return;
        }
        self.flow.gifts.push(Gift {
            function: self.function.id,
            value: value.id,
            read_from,
            receiver,
        });
    }

    fn bind_elements(&mut self, pattern: &HirForPattern, iterable: &HirExpr) {
        let slots = self.slots_of(iterable);
        for local in pattern.locals() {
            let element = Source::Value(self.name(Binding::Local(*local)));
            self.flow.sources.record(element, slots.iter().copied());
        }
    }

    /// `a[i] = value`: into a local array, the object goes where `a` goes; into the array
    /// of a field, it goes to the owner of the field. A row is part of the array it lies in.
    fn settle_element_store(&mut self, expr: &HirExpr) {
        let HirExprKind::Assign(store) = &expr.kind else {
            return;
        };
        let HirLValue::Index { receiver, .. } = &store.target else {
            return;
        };
        let array = receiver.enclosing_array();
        let stored = store.value.value_leaves_through_casts();
        if let HirExprKind::Local(local) = array.kind {
            let slots = Source::SlotOf(self.name(Binding::Local(local)));
            for value in &stored {
                let objects = self.read_from(value);
                self.flow.sources.record(slots, objects);
                self.settled.insert(value.id);
            }
        }
        if let HirExprKind::Field(field) = &array.kind {
            let receiver = Receiver::SlotIn(self.owner(&field.receiver));
            for value in &stored {
                let objects = self.read_from(value);
                self.push_gift(value, objects, receiver);
                self.settled.insert(value.id);
            }
        }
    }

    /// `self.field = a`, `a` being a local `T[]`: the field takes the objects of `a`, all
    /// but those that were its own.
    fn settle_refill(&mut self, expr: &HirExpr) {
        let Some(write) = expr.field_write() else {
            return;
        };
        let refilled = FieldRead {
            field: write.slot(),
            owner: self.owner(write.receiver),
        };
        let (Owner::SelfOf(_), Some(stored)) = (refilled.owner, write.stored) else {
            return;
        };
        for array in stored.value_leaves_through_casts() {
            if array.ty.is_dynamic_array() && array.stored_local().is_some() {
                let slots = self.slots_of(array);
                self.push_gift(array, slots, Receiver::Array(refilled));
                self.settled.insert(array.id);
            }
        }
    }

    /// Relate the parameters of every body `call` may run to its arguments. An argument
    /// of a body nothing names is given away.
    fn pass_to_callees(&mut self, call: &HirCallExpr) {
        match self.callees.bodies_run_by(&call.target) {
            Some(bodies) => {
                for body in bodies {
                    self.pass_arguments(body, &call.args, 0);
                }
            }
            None => {
                for argument in &call.args {
                    self.give(argument);
                }
            }
        }
    }

    /// An argument `call` keeps nothing of stays where it is, even when the result may be
    /// a part of it: that part is followed out of the callee ([`Holder::Result`]).
    fn settle_lent_arguments(&mut self, expr: &HirExpr, call: &HirCallExpr) {
        for (index, argument) in call.args.iter().enumerate() {
            if !self.calls.keeps_argument(expr, index) {
                self.settled.insert(argument.id);
            }
        }
    }

    /// `args` are the parameters of `callee` from `first` on.
    fn pass_arguments(&mut self, callee: FunctionId, args: &[HirExpr], first: usize) {
        let Some(body) = self.program.try_function(callee) else {
            return;
        };
        for (param, argument) in body.params.iter().skip(first).zip(args) {
            self.hold(Holder::Name(callee, Binding::Param(param.id)), argument);
        }
    }

    /// Where an object that goes with `value` may come from. A field's `T[]` given whole
    /// leaves with its buffer, and the field has no slot left to release.
    fn read_from(&self, value: &HirExpr) -> Vec<Source> {
        let value = value.peel_transparent();
        if let HirExprKind::Index(slot) = &value.kind {
            return self.slots_of(&slot.receiver);
        }
        let mut sources: Vec<Source> = self.holders_of(value).map(Source::Value).collect();
        let is_a_moved_buffer =
            matches!(value.kind, HirExprKind::Field(_)) && value.ty.is_dynamic_array();
        if !is_a_moved_buffer {
            sources.extend(self.slots_of(value));
        }
        sources
    }

    /// Where the objects in the slots of `array` may come from.
    fn slots_of(&self, array: &HirExpr) -> Vec<Source> {
        let array = array.peel_transparent();
        if !array.ty.holds_objects_in_slots() {
            return Vec::new();
        }
        if let HirExprKind::Index(row) = &array.kind {
            return self.slots_of(&row.receiver);
        }
        if let HirExprKind::Field(field) = &array.kind {
            return vec![Source::Field(FieldRead {
                field: field.slot(),
                owner: self.owner(&field.receiver),
            })];
        }
        self.holders_of(array).map(Source::SlotOf).collect()
    }

    /// The names and results `value` is, when it is one.
    fn holders_of(&self, value: &HirExpr) -> impl Iterator<Item = Holder> {
        let name = Binding::named_by(value).map(|binding| self.name(binding));
        let results = value
            .produced_by_call()
            .and_then(|result| self.callees.bodies_run_by(&result.call.target))
            .unwrap_or_default();
        name.into_iter()
            .chain(results.into_iter().map(Holder::Result))
    }

    fn owner(&self, receiver: &HirExpr) -> Owner {
        let receiver = receiver.peel_transparent();
        let names_self_param = self
            .function
            .kind
            .self_param()
            .is_some_and(|id| Binding::named_by(receiver) == Some(Binding::Param(id)));
        let is_self = names_self_param || matches!(receiver.kind, HirExprKind::SelfExpr);
        match is_self {
            true => Owner::SelfOf(self.function.id),
            false => Owner::Unknown,
        }
    }

    fn name(&self, binding: Binding) -> Holder {
        Holder::Name(self.function.id, binding)
    }
}
