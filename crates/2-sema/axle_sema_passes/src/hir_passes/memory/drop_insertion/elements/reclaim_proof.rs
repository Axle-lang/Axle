//! The deny-by-default walk an element reclaim asks: which array places are
//! written, never read.
//!
//! Entry: the candidate places, the callee facts, and what a slot of this body may
//! take over. Exit: the same candidates, minus every place an appearance refused.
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
//! - a `drop arr[i]` that empties its slot;
//! - the whole array lent to a call that keeps none of its objects (`reclaim_lends.rs`);
//! - a wait on the task a slot holds (`await arr[i]`), over before the next store;
//! - for a field, a whole-field store of a fresh, slot-owning buffer, made here or by a
//!   function that hands its objects over with it.
//!
//! Everything else refuses the place.
//!
//! The asymmetry with the teardown proof is the release's timing: this one runs
//! mid-scope, so a second name for the displaced object — a `let k = arr[i]`, a
//! storage-naming projection — would dangle from the store on.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::LocalId;
use axle_hir_core::verdict::FieldSlot;

use axle_hir::expr::{BufferFill, HirAssignExpr, HirExpr, HirExprKind, HirLValue};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_lvalue, walk_hir_stmt, HirVisit};

use axle_sema_facts::place::escape::FrameEscapes;

use crate::hir_passes::memory::drop_insertion::program::callee_returns::CalleeReturns;

use self::named_slots::HandedOut;
use super::lent_array_params::LentArrayParams;
use super::owned_array_producers::OwnedArrayProducers;
use super::reclaim_lends::LentObjects;
use super::slot_values::SlotValues;
use super::unrowed_kinds::stmt_kinds_without_row;

mod named_slots;

/// One array place the proof reasons about.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(super) enum Place {
    /// A binding of one body.
    Local(LocalId),
    /// A field of a standalone class or struct.
    Field(FieldSlot),
}

/// `let k = arr[i]`: a name for the object in a slot of a candidate.
///
/// A name that cannot escape the frame is a borrow that dies with the call. It stands as
/// long as nothing releases the object while it is alive, which the caller judges.
#[derive(Clone, Copy)]
pub(super) struct NamedSlot {
    pub(super) name: LocalId,
    pub(super) place: Place,
}

/// The walk both proofs share: it rejects a candidate at every appearance the
/// rows above do not clear.
pub(super) struct OwnershipScan<'a> {
    pub(super) candidates: &'a HashSet<Place>,
    /// What a call hands the caller — a resolved callee's verdict, or the join
    /// over every body a trait dispatch may run.
    pub(super) callees: CalleeReturns<'a>,
    /// The callees that hand back an array with its objects.
    pub(super) owned_arrays: &'a OwnedArrayProducers,
    /// The callees that keep no object of an array they borrow.
    pub(super) lent_arrays: &'a LentArrayParams,
    /// Which stored values a slot becomes the only holder of.
    pub(super) slot_values: SlotValues<'a>,
    pub(super) rejected: &'a mut HashSet<Place>,
    /// The function returns `Unit`, so its body tail is discarded: a store the
    /// builder parked in `result` is a statement, not a producer.
    pub(super) body_returns_unit: bool,
    /// The next `visit_block` is the function body; a nested block's tail is a
    /// value position like any other.
    pub(super) at_body: bool,
    /// The body's escaping locals: a slot named by one of them is refused.
    pub(super) escapes: &'a FrameEscapes,
    /// The names this body gives to objects of a candidate.
    pub(super) named: Vec<NamedSlot>,
    /// The lends of a candidate to the bodies this one calls.
    pub(super) lent: Vec<LentObjects>,
    /// Places this body stores into.
    pub(super) stored_here: HashSet<Place>,
    /// The names a `for` loop walks an array under ([`LocalRole::WalkedArray`]).
    pub(super) walked_arrays: HashSet<LocalId>,
    /// The candidate each of them stands for, once its declaration was met.
    pub(super) walks: HashMap<LocalId, Place>,
}

impl OwnershipScan<'_> {
    pub(super) fn reject(&mut self, place: Place) {
        self.rejected.insert(place);
    }

    /// Record `local` as the name a `for` loop walks the candidate `init` under: it then
    /// stands for the place, and its slots are read as the place's own. `false` for any
    /// other declaration, which is judged as one.
    #[must_use]
    fn note_walk(&mut self, local: LocalId, init: Option<&HirExpr>) -> bool {
        if !self.walked_arrays.contains(&local) {
            return false;
        }
        let Some(place) = init.and_then(|init| self.place(init)) else {
            return false;
        };
        self.walks.insert(local, place);
        true
    }

    fn reject_local_if_candidate(&mut self, local: LocalId) {
        if self.candidates.contains(&Place::Local(local)) {
            self.reject(Place::Local(local));
        }
    }

    /// `true` when every buffer `value` may be is one whose slots are the field's own.
    ///
    /// A buffer made here is judged by what is put in it. It is asked before the value is
    /// opened: past the block of a literal, only the name the block yields is left.
    fn is_fresh_buffer(&self, value: &HirExpr) -> bool {
        if let Some(elements) = value.elements_of_a_new_buffer() {
            let mut elements = elements.into_iter();
            return elements.all(|element| self.slot_values.moves_in(element));
        }
        match value.value_children() {
            Some(choices) => choices.into_iter().all(|one| self.is_fresh_buffer(one)),
            None => self.owns_its_slots(value),
        }
    }

    /// `true` for a `new T[n]`, a literal every element of which moves in, a name given
    /// up to the store, or what a callee filled with objects of its own.
    fn owns_its_slots(&self, value: &HirExpr) -> bool {
        match value.buffer_fill() {
            BufferFill::Zeroed => true,
            BufferFill::Literal(elements) => elements
                .iter()
                .all(|element| self.slot_values.moves_in(element)),
            BufferFill::LocalRead(local) => self.slot_values.takes_local(local),
            BufferFill::ParamRead(param) => self.slot_values.takes_param(param),
            BufferFill::Awaited | BufferFill::Other => self.is_filled_by_its_callee(value),
        }
    }

    /// `true` when `value` is the result of a call whose callee keeps no name for an
    /// object it put in the array.
    fn is_filled_by_its_callee(&self, value: &HirExpr) -> bool {
        value.produced_by_call().is_some_and(|result| {
            self.owned_arrays
                .call_returns(&result.call.target, self.callees.facts)
        })
    }

    /// Refuse a place this body both names an object of and stores into: the name may
    /// still be read when the store releases the object. The slots of a local array are
    /// stored into by its own body alone, so nothing else can release one.
    pub(super) fn reject_named_then_stored(&mut self) {
        let named = self.named.iter().map(|slot| slot.place);
        self.rejected
            .extend(named.filter(|place| self.stored_here.contains(place)));
    }

    /// `let k = arr[i]` is a second name for one object. The teardown walk tolerates it; a
    /// mid-scope release does not, so the place is refused unless `k` is a frame binding,
    /// whose life the caller judges.
    fn note_element_name(&mut self, name: LocalId, place: Place) {
        match self.escapes.escapes(name) {
            true => self.reject(place),
            false => self.named.push(NamedSlot { name, place }),
        }
    }

    /// The bookkeeping for a statement-position element store, the one store
    /// shape the rows clear.
    fn note_discarded_store(&mut self, place: Place, assign: &HirAssignExpr) {
        self.stored_here.insert(place);
        if !self.slot_values.moves_in(&assign.value) {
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
        match &stmt.kind {
            // A store in statement position discards its own value, so the
            // object reaches nothing but the slot. A store in value position
            // hands the pointer to a second consumer, and is refused below.
            HirStmtKind::Expression(expr) => match self.element_store(expr) {
                Some((place, assign)) => self.note_discarded_store(place, assign),
                None => self.visit_expr(expr),
            },
            HirStmtKind::VariableDecl(decl) => {
                if self.note_walk(decl.local, decl.init.as_ref()) {
                    return;
                }
                let read = decl.init.as_ref().and_then(|init| self.element_read(init));
                match read {
                    Some((place, idx)) => {
                        self.note_element_name(decl.local, place);
                        self.visit_expr(idx);
                    }
                    None => walk_hir_stmt(self, stmt),
                }
            }
            // A hand `drop arr[i]` releases the object and empties its slot, so it
            // displaces one as a store of `null` does.
            HirStmtKind::Free(operand) if self.emptied_slot(operand).is_some() => {
                self.stored_here.extend(self.emptied_slot(operand));
            }
            stmt_kinds_without_row!() => walk_hir_stmt(self, stmt),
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
        if let Some((_, idx, inner_idx)) = self.scalar_through_element_buffer(expr) {
            self.visit_expr(idx);
            if let Some(inner_idx) = inner_idx {
                self.visit_expr(inner_idx);
            }
            return;
        }

        if let Some(read) = self.projected_element(expr) {
            match read.handed_out {
                HandedOut::Copy => {}
                HandedOut::Storage => self.reject(read.place),
            }
            self.visit_expr(read.index);
            return;
        }

        if let Some(idx) = self.waited_slot(expr) {
            self.visit_expr(idx);
            if let HirExprKind::AwaitTimeout(timed) = &expr.kind {
                self.visit_expr(&timed.deadline);
            }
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
                    let place = Place::Field(FieldSlot {
                        origin: *origin,
                        index: *index,
                    });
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
    }
}
