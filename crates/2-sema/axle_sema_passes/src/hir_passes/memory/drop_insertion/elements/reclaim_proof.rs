//! The deny-by-default walk an element reclaim asks: which array places are
//! written, never read.
//!
//! Entry: the candidate places, the callee facts, and the body's clean-temp
//! set. Exit: the same candidates, minus every place an appearance refused.
//!
//! The two callers (`element_reclaim.rs`) seed it with a body's locals or the
//! program's `T[]` fields; nothing here decides which places are candidates.
//!
//! # The rows it clears
//!
//! - `arr.length` — a header read, never a slot;
//! - a scalar field of a slot's object (`arr[i].v`) — a copied value re-read
//!   from the slot the next time;
//! - a write of one of its fields through the slot (`arr[i].v = …`);
//! - a scalar read or written through the buffer a `T[][]` slot holds
//!   (`arr[i][j]`, `arr[i].length`, `arr[i][j] = …`);
//! - a statement-position `arr[i] = <fresh unique owner>`;
//! - for a field, a whole-field store of a fresh, slot-owning buffer.
//!
//! Everything else refuses the place.
//!
//! The asymmetry with the teardown proof is the release's timing: this one runs
//! mid-scope, so a second name for the displaced object — a `let k = arr[i]`, a
//! storage-naming projection — would dangle from the store on.

use std::collections::HashSet;

use axle_hir_core::ids::{LocalId, ParamId, TypeId};

use axle_hir::expr::{HirAssignExpr, HirExpr, HirExprKind, HirLValue, SlotFill};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_lvalue, walk_hir_stmt, HirVisit};

use axle_sema_facts::ownership::reclaim::is_fresh_owned_alloc;
use axle_sema_facts::place::escape::FrameEscapes;

use crate::hir_passes::memory::drop_insertion::program::callee_returns::CalleeReturns;

use super::binding_life::BindingLife;
use super::unrowed_kinds::stmt_kinds_without_row;

/// One array place the proof reasons about.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(super) enum Place {
    /// A binding of one body.
    Local(LocalId),
    /// A field of a standalone class or struct.
    Field { origin: TypeId, index: u32 },
}

/// How an element read of a candidate is judged.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ReadPolicy {
    /// Any read refuses the place — the strict question a *displaced buffer*
    /// asks, because a read may have moved an element out.
    Strict,
    /// A read bound to a local that cannot escape is a borrow that dies with
    /// the call, so it does not alias past a store in another function —
    /// provided no code runs while it is live ([`BindingLife`]). A read in any
    /// other position still refuses.
    NonEscapingBinding,
}

/// The walk both proofs share: it rejects a candidate at every appearance the
/// rows above do not clear.
pub(super) struct OwnershipScan<'a> {
    pub(super) candidates: &'a HashSet<Place>,
    /// What a call hands the caller — a resolved callee's verdict, or the join
    /// over every body a trait dispatch may run.
    pub(super) callees: CalleeReturns<'a>,
    /// Locals holding a value this body allocated, read nowhere but the place
    /// that takes it over — the same `clean_move_in_locals` verdict `field_plan`
    /// reads for a buffer store.
    pub(super) clean: &'a HashSet<u32>,
    pub(super) rejected: &'a mut HashSet<Place>,
    /// The function returns `Unit`, so its body tail is discarded: a store the
    /// builder parked in `result` is a statement, not a producer.
    pub(super) body_returns_unit: bool,
    /// The next `visit_block` is the function body; a nested block's tail is a
    /// value position like any other.
    pub(super) at_body: bool,
    /// How an element read is judged — see [`ReadPolicy`].
    pub(super) read_policy: ReadPolicy,
    /// The body's escaping locals, when the policy admits a binding read.
    pub(super) escapes: Option<&'a FrameEscapes>,
    /// The body's `own` parameters. A store of one moves the caller's value
    /// in, exactly as a clean single-owner temp does.
    pub(super) own_params: &'a HashSet<ParamId>,
    /// Places this body read through an admitted binding.
    pub(super) read_here: HashSet<Place>,
    /// Places this body stores into.
    pub(super) stored_here: HashSet<Place>,
    /// The admitted bindings, against the code that runs while each is live.
    pub(super) bindings: BindingLife,
}

impl OwnershipScan<'_> {
    /// The candidate place an expression names outright, if any.
    pub(super) fn place(&self, expr: &HirExpr) -> Option<Place> {
        match &expr.peel_transparent().kind {
            HirExprKind::Local(id) => self
                .candidates
                .contains(&Place::Local(*id))
                .then_some(Place::Local(*id)),
            HirExprKind::Field(fe) => {
                let place = Place::Field {
                    origin: fe.origin,
                    index: fe.index,
                };
                self.candidates.contains(&place).then_some(place)
            }
            _ => None,
        }
    }

    /// `Some((place, index))` when `expr` reads one slot of a candidate.
    pub(super) fn element_read<'e>(&self, expr: &'e HirExpr) -> Option<(Place, &'e HirExpr)> {
        let HirExprKind::Index(index) = &expr.kind else {
            return None;
        };
        self.place(&index.receiver)
            .map(|place| (place, &*index.idx))
    }

    /// `Some((place, assign))` when `expr` stores into one slot of a candidate.
    fn element_store<'e>(&self, expr: &'e HirExpr) -> Option<(Place, &'e HirAssignExpr)> {
        let HirExprKind::Assign(assign) = &expr.kind else {
            return None;
        };
        let HirLValue::Index { receiver, .. } = &assign.target else {
            return None;
        };
        self.place(receiver).map(|place| (place, assign))
    }

    fn reject(&mut self, place: Place) {
        self.rejected.insert(place);
    }

    fn reject_local_if_candidate(&mut self, local: LocalId) {
        if self.candidates.contains(&Place::Local(local)) {
            self.reject(Place::Local(local));
        }
    }

    /// The index of a write target that addresses one slot of a candidate, in
    /// which case the receiver is the store, not a read.
    fn store_target_index<'e>(&self, lvalue: &'e HirLValue) -> Option<&'e HirExpr> {
        let HirLValue::Index { receiver, idx, .. } = lvalue else {
            return None;
        };
        self.place(receiver).is_some().then_some(idx)
    }

    /// `Some(index)` when `lvalue` writes one field **through** a slot object
    /// (`arr[i].v = …`). The object stays in its slot; only one of its fields is
    /// written, which names nothing here.
    fn field_write_through_element<'e>(&self, lvalue: &'e HirLValue) -> Option<&'e HirExpr> {
        let HirLValue::Field { receiver, .. } = lvalue else {
            return None;
        };
        self.element_read(receiver).map(|(_, idx)| idx)
    }

    /// `Some((place, index, names_storage))` when `expr` reads one field of a
    /// candidate's slot object. A scalar field is a copied value re-read from
    /// the slot at every use; a field that names storage hands out a pointer the
    /// release would dangle, so the caller refuses it.
    pub(super) fn projected_element<'e>(
        &self,
        expr: &'e HirExpr,
    ) -> Option<(Place, &'e HirExpr, bool)> {
        let (HirExprKind::Field(field) | HirExprKind::SafeField(field)) = &expr.kind else {
            return None;
        };
        let (place, idx) = self.element_read(&field.receiver)?;
        // `can_carry_storage` already includes `names_heap_storage`, and adds a
        // struct value, which can carry the pointers its own fields hold: the
        // same reading a fresh struct literal is judged by.
        let view = expr.ty.can_carry_storage();
        Some((place, idx, view))
    }

    fn reject_projected(&mut self, place: Place, names_storage: bool) {
        if names_storage {
            self.reject(place);
        }
    }

    /// `true` when `value` moves in an object nothing else owns: an allocation
    /// made here — an object, or the `new T[n]` a `T[][]` slot takes — a null,
    /// a clean single-owner temp, a struct literal over fresh storage, or a call
    /// whose every return path leaves the caller the sole owner.
    fn moves_in_unique_object(&self, value: &HirExpr) -> bool {
        match value.slot_fill() {
            SlotFill::NewObject | SlotFill::Null | SlotFill::ZeroedBuffer => true,
            SlotFill::LocalRead(local) => self.clean.contains(&local.0),
            SlotFill::ParamRead(param) => self.own_params.contains(&param),
            SlotFill::Call(call) => self.callees.hands_over(&call.target),
            SlotFill::StructLiteral(literal) => is_fresh_owned_alloc(literal),
            SlotFill::ArrayLiteral(_) | SlotFill::Awaited | SlotFill::Other => false,
        }
    }

    /// `true` when `value` is a buffer whose slots are the field's own: a
    /// `new T[n]` (zeroed, so its slots are null until written), a literal
    /// every element of which is a fresh unique object, or a clean single-owner
    /// temp holding one. `ArrayRepeat` and `ArrayConcat` are refused: the first
    /// writes one object into every slot, the second copies element pointers out
    /// of two arrays, so both make the slots aliases.
    fn is_fresh_buffer(&self, value: &HirExpr) -> bool {
        match value.slot_fill() {
            SlotFill::ZeroedBuffer => true,
            SlotFill::ArrayLiteral(elements) => elements
                .iter()
                .all(|element| self.moves_in_unique_object(element)),
            SlotFill::LocalRead(local) => self.clean.contains(&local.0),
            SlotFill::ParamRead(param) => self.own_params.contains(&param),
            SlotFill::NewObject
            | SlotFill::Null
            | SlotFill::StructLiteral(_)
            | SlotFill::Call(_)
            | SlotFill::Awaited
            | SlotFill::Other => false,
        }
    }

    /// `true` when a read bound to `local` is a borrow that dies with the call,
    /// so it cannot alias past a store in another function.
    fn read_is_a_frame_binding(&self, local: LocalId) -> bool {
        match self.read_policy {
            ReadPolicy::Strict => false,
            ReadPolicy::NonEscapingBinding => {
                self.escapes.is_some_and(|escapes| !escapes.escapes(local))
            }
        }
    }

    /// Refuse a place this body both read through a binding and stored into:
    /// the binding may still name the object when the store reclaims it.
    pub(super) fn reject_read_then_written(&mut self) {
        let both: Vec<Place> = self
            .read_here
            .iter()
            .filter(|place| self.stored_here.contains(place))
            .copied()
            .collect();
        for place in both {
            self.reject(place);
        }
    }

    /// The bookkeeping for a statement-position element store, the one store
    /// shape the rows clear.
    fn note_discarded_store(&mut self, place: Place, assign: &HirAssignExpr) {
        self.stored_here.insert(place);
        if !self.moves_in_unique_object(&assign.value) {
            self.reject(place);
        }
        if let HirLValue::Index { idx, .. } = &assign.target {
            self.visit_expr(idx);
        }
        self.visit_expr(&assign.value);
    }
}

impl HirVisit for OwnershipScan<'_> {
    fn visit_block(&mut self, block: &HirBlock) {
        let body = core::mem::take(&mut self.at_body);
        for stmt in &block.stmts {
            self.visit_stmt(stmt);
        }
        let Some(result) = &block.result else {
            return;
        };
        // A `Unit` body parks its last statement in `result`; the store's value
        // is discarded, so it clears the same row a statement-position store
        // does. A non-`Unit` body returns that value, and the reject below
        // stands.
        if body && self.body_returns_unit {
            if let Some((place, assign)) = self.element_store(result) {
                self.note_discarded_store(place, assign);
                return;
            }
        }
        self.visit_expr(result);
    }

    fn visit_stmt(&mut self, stmt: &HirStmt) {
        let is_loop = stmt.kind.as_loop().is_some();
        if is_loop {
            self.bindings.enter_loop();
        }
        if matches!(stmt.kind, HirStmtKind::Defer(_)) {
            self.bindings.pin_to_body_end();
        }
        match &stmt.kind {
            // A store in statement position discards its own value, so the
            // object reaches nothing but the slot. A store in value position
            // hands the pointer to a second consumer, and is refused below.
            HirStmtKind::Expression(expr) => match self.element_store(expr) {
                Some((place, assign)) => self.note_discarded_store(place, assign),
                None => self.visit_expr(expr),
            },
            // `let k = arr[i]` is a second name for one object. The teardown
            // walk tolerates it; a mid-scope release does not, so the place is
            // refused unless `k` is a frame binding ([`BindingLife`] then holds
            // its live range).
            HirStmtKind::VariableDecl(decl) => {
                let read = decl.init.as_ref().and_then(|init| self.element_read(init));
                match read {
                    Some((place, idx)) => {
                        if self.read_is_a_frame_binding(decl.local) {
                            self.read_here.insert(place);
                            self.bindings.admit(decl.local, place);
                        } else {
                            self.reject(place);
                        }
                        self.visit_expr(idx);
                    }
                    None => walk_hir_stmt(self, stmt),
                }
            }
            stmt_kinds_without_row!() => walk_hir_stmt(self, stmt),
        }
        if is_loop {
            self.bindings.exit_loop();
        }
    }

    /// A write target `arr[i] = …` is the store, not a read: the receiver is
    /// skipped and the index still walked. A write to the whole place (a local
    /// rebinding, a field's buffer store) is handled on the assignment itself.
    fn visit_lvalue(&mut self, lvalue: &HirLValue) {
        if let Some(idx) = self.store_target_index(lvalue) {
            self.visit_expr(idx);
            return;
        }
        if let Some(idx) = self.field_write_through_element(lvalue) {
            self.visit_expr(idx);
            return;
        }
        if let Some((idx, inner_idx)) = self.scalar_write_through_element_buffer(lvalue) {
            self.visit_expr(idx);
            self.visit_expr(inner_idx);
            return;
        }
        if let HirLValue::Local(id) = lvalue {
            self.reject_local_if_candidate(*id);
        }
        walk_hir_lvalue(self, lvalue);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Local(id) = &expr.kind {
            self.bindings.pass(*id);
        }
        if let Some((_, idx, inner_idx)) = self.scalar_through_element_buffer(expr) {
            self.visit_expr(idx);
            if let Some(inner_idx) = inner_idx {
                self.visit_expr(inner_idx);
            }
            return;
        }

        // A scalar field of a slot's object is re-read from the slot at every
        // use; a field that names storage is a borrowed view the release would
        // dangle.
        if let Some((place, idx, names_storage)) = self.projected_element(expr) {
            self.reject_projected(place, names_storage);
            self.visit_expr(idx);
            return;
        }

        // Any other element read — as an argument, an operand, a return value —
        // hands the object somewhere this walk cannot follow, and may outlive
        // the store that would release it.
        if let Some((place, idx)) = self.element_read(expr) {
            self.reject(place);
            self.visit_expr(idx);
            return;
        }

        // `arr.length` reads the header, never a slot.
        let reads_length = matches!(
            &expr.kind,
            HirExprKind::ArrayLen(len) if self.place(&len.receiver).is_some()
        );
        if reads_length {
            return;
        }

        // The whole array by any bare appearance — a kept argument, a cast,
        // an aggregate operand, a returned value. A lend is stepped over by
        // the call that makes it.
        if let Some(place) = self.place(expr) {
            self.reject(place);
            return;
        }

        // Reached here, a store sits in value position (a block tail, an
        // operand): its value is a second consumer of the pointer. A whole-field
        // buffer store is judged by the buffer it places.
        if let HirExprKind::Assign(assign) = &expr.kind {
            match &assign.target {
                HirLValue::Index { receiver, .. } => {
                    if let Some(place) = self.place(receiver) {
                        self.reject(place);
                    }
                }
                HirLValue::Field { origin, index, .. } => {
                    let place = Place::Field {
                        origin: *origin,
                        index: *index,
                    };
                    if self.candidates.contains(&place) && !self.is_fresh_buffer(&assign.value) {
                        self.reject(place);
                    }
                }
                HirLValue::Local(_)
                | HirLValue::Param(_)
                | HirLValue::Deref(_)
                | HirLValue::Error => {}
            }
        }
        self.walk_operands(expr);

        // Code that runs while a binding still names a slot's object may store
        // into that slot and release the object.
        for place in self.bindings.named_after(expr) {
            self.reject(place);
        }
    }
}
