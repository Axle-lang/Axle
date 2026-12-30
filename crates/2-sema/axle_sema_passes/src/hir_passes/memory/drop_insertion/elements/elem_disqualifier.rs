//! The appearance walk behind [`super::elem_ownership`]: every way a candidate
//! buffer's objects can acquire a second owner.
//!
//! Deny by default: every appearance of a candidate disqualifies it unless it
//! is a statement-position `arr[i] = <fresh object>` store, an `arr.length`
//! read, an element or something inside one that is only looked at or written into
//! ([`looks`]), or an array lent whole to a parameter that keeps nothing of it
//! (a `let k = arr[i]` is a second *name*, never a second owner).
//! Enumerating the leaking positions instead fails open on the position nobody
//! thought of, silently; asked this way round, a `return arr[i]` at an
//! unstable index, an `obj.f = arr[i]`, a `spawn take(arr)`, a future variant's
//! shape are all just appearances not in the allowlist.
//!
//! The statement-position qualifier matters: `arr[0] = new Node()` as a block
//! tail hands that object to whatever consumes the block while the slot keeps
//! it.
//!
//! Entry: the candidate set the ownership proof named, and the function body as
//! the author wrote it. Exit: the candidates disqualified — the complement is
//! the set whose slots this teardown alone releases.

mod looks;
mod parts;
mod stores;

#[cfg(test)]
mod tests;

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::LocalId;

use axle_hir::expr::{HirExpr, HirExprKind, HirIndexExpr, HirLValue};
use axle_hir::program::HirFunction;
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_function, walk_hir_lvalue, walk_hir_stmt, HirVisit};

use crate::hir_passes::memory::drop_insertion::program::callee_returns::CalleeReturns;

use super::appearance_modes::{OwnArgs, Returns};
use super::array_aliases::{self, ArrayAliases};
use super::elem_ownership::ElementFacts;
use super::lent_array_params::LentArrayParams;
use super::slot_values::SlotValues;
use super::taken_element::TakenElement;
use super::unrowed_kinds::stmt_kinds_without_row;

/// What the appearance walk of one body is asked, named so the sets of one
/// type cannot be swapped at the call.
pub(in super::super) struct DisqualifyInputs<'a, 'x, 'y> {
    /// The buffers the ownership proof named, second names included.
    pub(in super::super) candidates: &'a HashSet<LocalId>,
    /// The callee and storage facts the rows read.
    pub(in super::super) facts: &'a ElementFacts<'x, 'y>,
    /// The body, as the author wrote it.
    pub(in super::super) function: &'a HirFunction,
    /// What a `return <candidate>` means to the caller.
    pub(in super::super) returns: Returns,
    /// The bindings whose buffer arrives by a store.
    pub(in super::super) deferred: &'a HashSet<LocalId>,
    /// Whether handing a candidate whole to an `own` parameter departs it.
    pub(in super::super) own_args: OwnArgs<'a>,
    /// The second names of the candidates.
    pub(in super::super) aliases: &'a ArrayAliases,
}

impl DisqualifyInputs<'_, '_, '_> {
    /// Every candidate the body disqualifies.
    pub(in super::super) fn disqualified(self) -> HashSet<LocalId> {
        let DisqualifyInputs {
            candidates,
            facts,
            function: f,
            returns,
            deferred,
            own_args,
            aliases,
        } = self;
        let acquires = |value: &HirExpr| facts.acquires_a_fresh_buffer(value);
        let mut walk = Disqualifier {
            candidates,
            function: f,
            callees: facts.callees,
            lent_arrays: facts.lent_arrays,
            // The same question the candidate set asks: a `null` binding filled by
            // a store the producer verdict clears is an acquisition, not a
            // rebinding of storage this walk never examined.
            deferred,
            acquires: &acquires,
            slot_values: facts.slot_values(),
            returns,
            own_args,
            aliases,
            out: HashSet::new(),
            part_names: HashMap::new(),
            rebound: HashSet::new(),
        };
        walk_hir_function(&mut walk, f);
        walk.disqualify_rebound_under_a_name();
        walk.out
    }
}

struct Disqualifier<'a> {
    candidates: &'a HashSet<LocalId>,
    /// The body, for what its locals are declared as.
    function: &'a HirFunction,
    /// What a call hands the caller, and the callee conventions behind it.
    callees: CalleeReturns<'a>,
    /// The parameters whose body parks no object of the array it borrows.
    lent_arrays: &'a LentArrayParams,
    /// The bindings whose value arrives by a store — the acquisition is not a
    /// rebinding, and [`Self::visit_expr`] clears it.
    deferred: &'a HashSet<LocalId>,
    /// Whether one store's value is a buffer this scope acquired
    /// ([`ElementFacts::acquires_a_fresh_buffer`]).
    acquires: &'a dyn Fn(&HirExpr) -> bool,
    /// Which stored values a slot becomes the only holder of.
    slot_values: SlotValues<'a>,
    returns: Returns,
    own_args: OwnArgs<'a>,
    /// The second names of candidates (`let b = a`), judged with their source.
    aliases: &'a ArrayAliases,
    out: HashSet<LocalId>,
    /// Locals bound to a part of a candidate ([`parts`]), and the arrays it may come
    /// from. A second name, never a second owner: every appearance of the name is
    /// judged by the same rows as `arr[i]` itself.
    part_names: HashMap<LocalId, Vec<LocalId>>,
    /// Candidates re-bound in statement position to a buffer this scope
    /// acquired ([`Disqualifier::rebinds_to_acquired`]).
    rebound: HashSet<LocalId>,
}

impl Disqualifier<'_> {
    fn is_candidate(&self, id: LocalId) -> bool {
        self.candidates.contains(&id)
    }

    /// Refuse `arrays`: one of their objects may have acquired a second owner.
    fn disqualify(&mut self, arrays: impl IntoIterator<Item = LocalId>) {
        self.out.extend(arrays);
    }

    /// Refuse an array re-bound while a local names one of its objects: the displaced
    /// buffer is released at the store, mid-scope, and the name would outlive it.
    fn disqualify_rebound_under_a_name(&mut self) {
        let named = self.part_names.values().flatten().copied();
        let rebound = named.filter(|array| self.rebound.contains(array));
        self.out.extend(rebound);
    }

    /// The candidate a bare `Local` names, if any.
    fn bare_candidate(&self, e: &HirExpr) -> Option<LocalId> {
        match e.peel_transparent().kind {
            HirExprKind::Local(id) if self.is_candidate(id) => Some(id),
            _ => None,
        }
    }

    /// The candidate whose storage the slots of `array` lie in: `array` itself, or the
    /// `T[N][M]` it is a row of.
    fn array_holding(&self, array: &HirExpr) -> Option<LocalId> {
        self.bare_candidate(array.enclosing_array())
    }

    /// Judge what runs before a slot of `array`, a candidate or a row of one, is
    /// reached: the indices of the rows.
    fn visit_way_to_slots(&mut self, array: &HirExpr) {
        match self.bare_candidate(array) {
            Some(_) => self.visit_ahead_of_name(array),
            None => self.look_at(array),
        }
    }

    /// The candidates `value` names, when it names nothing else
    /// ([`array_aliases::arrays_named_by`]).
    fn whole_arrays_named_by(&self, value: &HirExpr) -> Option<HashSet<LocalId>> {
        array_aliases::arrays_named_by(value, &|local| self.is_candidate(local))
    }

    /// `Some((a, d))` when `value` is `a = d`, a store giving a candidate the name of
    /// another: both names are in one group ([`ArrayAliases`]).
    fn joins_another_array<'e>(&self, value: &'e HirExpr) -> Option<(LocalId, &'e HirExpr)> {
        let HirExprKind::Assign(store) = &value.kind else {
            return None;
        };
        let HirLValue::Local(name) = store.target else {
            return None;
        };
        let joins = self.is_candidate(name) && self.whole_arrays_named_by(&store.value).is_some();
        joins.then_some((name, &store.value))
    }

    /// Judge what runs to choose between the arrays `value` names. The names
    /// themselves go to another name of their group, which is no exposure.
    fn visit_choice_of_arrays(&mut self, value: &HirExpr) {
        if let HirExprKind::Ternary(choice) = &value.kind {
            self.visit_expr(&choice.cond);
            self.visit_choice_of_arrays(&choice.then_expr);
            self.visit_choice_of_arrays(&choice.else_expr);
        }
    }

    /// Judge what runs before a candidate `e` names is read:
    /// `{ arr[0] = held(h); arr }` names `arr`, and that store fills one of its
    /// slots.
    fn visit_ahead_of_name(&mut self, e: &HirExpr) {
        for stmt in e.peeled_statements() {
            self.visit_stmt(stmt);
        }
    }

    /// `true` when the slots of `array`, a candidate, are the only ones its objects lie
    /// in: emptying one then hides the object from the teardown.
    ///
    /// Two names of a `T[]` share one buffer. A copy of a `T[N]` has slots of its own,
    /// and the array it copies still releases what was taken out of the copy.
    fn holds_the_only_slots(&self, array: &HirExpr) -> bool {
        self.bare_candidate(array)
            .is_some_and(|name| !array.ty.is_static_array() || !self.aliases.is_grouped(name))
    }

    /// `true` when `e` is `candidate[slot]` and the release of it empties that
    /// slot afterwards: `explicit_free` clears on the same predicate, whatever the
    /// array, and only a candidate is judged here.
    fn names_a_clearable_slot(&self, e: &HirExpr) -> bool {
        let HirExprKind::Index(slot) = &e.kind else {
            return false;
        };
        slot.names_a_stable_slot() && self.holds_the_only_slots(&slot.receiver)
    }

    /// `Some((array, index))` when `e` reads one element of a candidate.
    fn element_read<'e>(&self, e: &'e HirExpr) -> Option<(LocalId, &'e HirExpr)> {
        let HirExprKind::Index(i) = &e.kind else {
            return None;
        };
        match i.receiver.kind {
            HirExprKind::Local(id) if self.is_candidate(id) => Some((id, &i.idx)),
            _ => None,
        }
    }

    /// The slot a `return arr[i]` takes its object out of, `arr` a candidate:
    /// the walk empties the slot before the teardown (`walk::return_exit`), so
    /// the caller receives the object's one name.
    fn taken_out_slot<'e>(&self, value: &'e HirExpr) -> Option<&'e HirIndexExpr> {
        let taken = TakenElement::of(value)?;
        self.holds_the_only_slots(&taken.slot.receiver)
            .then_some(taken.slot)
    }

    /// Judge what a `return` hands out.
    ///
    /// The whole array leaves with its slots, and the caller's own proof is what the
    /// producer verdict asks about. One stable object slot is taken out of the buffer
    /// before the teardown. Any other element handed out disqualifies.
    fn visit_returned(&mut self, value: &HirExpr) {
        if let Some(slot) = self.taken_out_slot(value) {
            self.visit_expr(&slot.idx);
            return;
        }
        let leaves_whole =
            self.returns == Returns::HandOver && self.bare_candidate(value).is_some();
        match leaves_whole {
            true => self.visit_ahead_of_name(value),
            false => self.visit_expr(value),
        }
    }

    /// Judge an expression whose value the statement drops: a store moves its object
    /// into the slot and nowhere else, and a call's result is only looked at.
    fn visit_discarded(&mut self, value: &HirExpr) {
        if let Some((array, store)) = self.element_store(value) {
            self.note_discarded_store(array, store);
            return;
        }
        if let Some((array, buffer)) = self.rebinds_to_acquired(value) {
            self.rebound.insert(array);
            self.judge_taken_over(array, buffer);
            return;
        }
        if let Some((array, joined)) = self.joins_another_array(value) {
            self.rebound.insert(array);
            self.visit_choice_of_arrays(joined);
            return;
        }
        self.look_at(value);
    }

    /// Judge `let local = init`. A part gets a second name, which is no exposure: what
    /// the name is then used for goes through the same rows.
    fn visit_initialiser(&mut self, local: LocalId, init: &HirExpr) {
        let arrays = self.arrays_behind(init);
        if arrays.is_empty() {
            self.judge_taken_over(local, init);
            return;
        }
        // A second name outlives a hand-over, and the callee then releases the object
        // it names.
        if self.own_args.may_hand_over() {
            self.disqualify(arrays.iter().copied());
        }
        self.part_names.insert(local, arrays);
        self.look_at(init);
    }

    /// `local = …` makes an array's name, or a part's, stand for storage this walk
    /// never examined.
    fn disqualify_rebound_name(&mut self, local: LocalId) {
        if self.is_candidate(local) {
            self.disqualify([local]);
        }
        if let Some(arrays) = self.part_names.get(&local) {
            self.out.extend(arrays.iter().copied());
        }
    }
}

impl HirVisit for Disqualifier<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        match &stmt.kind {
            HirStmtKind::Return(Some(value)) => self.visit_returned(value),
            HirStmtKind::Expression(value) => self.visit_discarded(value),

            // `let b = arr` is a second name of the buffer, judged in one group with
            // `arr` (`ArrayAliases`): its own appearances go through the same rows.
            HirStmtKind::VariableDecl(decl) => match &decl.init {
                Some(init) if self.aliases.is_second_name(decl.local) => {
                    self.visit_choice_of_arrays(init);
                }
                Some(init) => self.visit_initialiser(decl.local, init),
                None => {}
            },

            HirStmtKind::ForOf(each) if self.walks_numbers_of_a_part(each) => {
                self.look_at(&each.iterable);
                self.visit_block(&each.body);
            }

            // A hand `drop arr` is the teardown itself: it withholds the
            // scope-exit release, so the walk it lowers to is the only one that
            // visits the slots. It names the buffer, not an element.
            HirStmtKind::Free(operand) if self.bare_candidate(operand).is_some() => {
                self.visit_ahead_of_name(operand);
            }

            // A hand `drop arr[i]` empties its slot, so the array's own walk
            // finds nothing there and still visits the siblings.
            HirStmtKind::Free(operand) if self.names_a_clearable_slot(operand) => {}
            stmt_kinds_without_row!() => walk_hir_stmt(self, stmt),
        }
    }

    /// A write target `arr[i] = …` is the store, not an exposure: the receiver is
    /// skipped and the index still walked. What the store moves in is judged on the
    /// store. A rebinding is asked here and not on each assignment form, so every
    /// spelling of one is covered.
    fn visit_lvalue(&mut self, target: &HirLValue) {
        if let HirLValue::Index { receiver, idx, .. } = target {
            if self.array_holding(receiver).is_some() {
                self.visit_way_to_slots(receiver);
                self.visit_expr(idx);
                return;
            }
        }
        if self.writes_inside_a_part(target) {
            return;
        }
        if let HirLValue::Local(local) = target {
            self.disqualify_rebound_name(*local);
        }
        walk_hir_lvalue(self, target);
    }

    /// An expression whose value goes on, to a place this walk cannot follow: a
    /// candidate, or a part of one, is refused. The positions that only look are
    /// cleared before they get here ([`Self::look_at`]).
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let Some(array) = self.bare_candidate(expr) {
            self.disqualify([array]);
            self.visit_ahead_of_name(expr);
            return;
        }
        let arrays = self.arrays_behind(expr);
        match arrays.is_empty() {
            true => self.visit_operands(expr),
            false => {
                self.disqualify(arrays);
                self.look_at(expr);
            }
        }
    }
}
