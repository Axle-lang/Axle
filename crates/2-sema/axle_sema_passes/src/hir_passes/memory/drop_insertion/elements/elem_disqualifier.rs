//! The appearance walk behind [`super::elem_ownership`]: every way a candidate
//! buffer's objects can acquire a second owner.
//!
//! Deny by default: every appearance of a candidate disqualifies it unless it
//! is a statement-position `arr[i] = <fresh object>` store, an `arr.length`
//! read, an `arr[i]` field-receiver — read or written through — a scalar read
//! or written through the buffer an `arr[i]` of a `T[][]` holds, an `arr[i]`
//! argument of a proven non-retaining parameter, or an array of structs lent
//! whole to one (a `let k = arr[i]` is a second *name*, never a second owner).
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

mod stores;
mod through_slot;

#[cfg(test)]
mod tests;

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::LocalId;

use axle_hir::expr::{HirExpr, HirExprKind, HirIndexExpr, HirLValue};
use axle_hir::program::HirFunction;
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{
    walk_hir_expr, walk_hir_function, walk_hir_lvalue, walk_hir_stmt, HirVisit,
};

use crate::hir_passes::memory::drop_insertion::program::callee_returns::CalleeReturns;

use super::appearance_modes::{OwnArgs, Returns};
use super::array_aliases::ArrayAliases;
use super::elem_ownership::ElementFacts;
use super::taken_element::TakenElement;
use super::unrowed_kinds::{expr_kinds_without_row, stmt_kinds_without_row};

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
        let fresh_by_shape = |value: &HirExpr| facts.stores_fresh_object_shape(value);
        let mut d = Disqualifier {
            candidates,
            callees: facts.callees,
            // The same question the candidate set asks: a `null` binding filled by
            // a store the producer verdict clears is an acquisition, not a
            // rebinding of storage this walk never examined.
            deferred,
            acquires: &acquires,
            fresh_by_shape: &fresh_by_shape,
            clean_temps: facts.clean_temps,
            returns,
            own_args,
            aliases,
            out: HashSet::new(),
            elem_alias: HashMap::new(),
            rebound: HashSet::new(),
        };
        walk_hir_function(&mut d, f);
        // The displaced buffer is released at the store, mid-scope: an element's
        // second name would outlive it.
        for arr in d.elem_alias.values() {
            if d.rebound.contains(arr) {
                d.out.insert(*arr);
            }
        }
        d.out
    }
}

struct Disqualifier<'a> {
    candidates: &'a HashSet<LocalId>,
    /// What a call hands the caller, and the callee conventions behind it.
    callees: CalleeReturns<'a>,
    /// The bindings whose value arrives by a store — the acquisition is not a
    /// rebinding, and [`Self::visit_expr`] clears it.
    deferred: &'a HashSet<LocalId>,
    /// Whether one store's value is a buffer this scope acquired
    /// ([`ElementFacts::acquires_a_fresh_buffer`]).
    acquires: &'a dyn Fn(&HirExpr) -> bool,
    /// Whether one stored value is a unique owner by its shape alone
    /// ([`ElementFacts::stores_fresh_object_shape`]).
    fresh_by_shape: &'a dyn Fn(&HirExpr) -> bool,
    /// Locals holding a value this body allocated, that nothing else reads and
    /// that owes no release of its own — `clean_move_in_locals`, the same
    /// verdict `field_plan` uses to decide whether a store into an owned
    /// field takes over a unique owner.
    clean_temps: &'a HashSet<LocalId>,
    returns: Returns,
    own_args: OwnArgs<'a>,
    /// The second names of candidates (`let b = a`), judged with their source.
    aliases: &'a ArrayAliases,
    out: HashSet<LocalId>,
    /// Locals bound to a candidate's element read (`let k = arr[i]`) → the
    /// array whose object they name. A second name, never a second owner: every
    /// appearance of the alias is judged by the same rows as `arr[i]` itself.
    elem_alias: HashMap<LocalId, LocalId>,
    /// Candidates re-bound in statement position to a buffer this scope
    /// acquired ([`Disqualifier::rebinds_to_acquired`]).
    rebound: HashSet<LocalId>,
}

impl Disqualifier<'_> {
    fn is_candidate(&self, id: LocalId) -> bool {
        self.candidates.contains(&id)
    }

    /// The candidate a bare `Local` names, if any.
    fn bare_candidate(&self, e: &HirExpr) -> Option<LocalId> {
        match e.peel_transparent().kind {
            HirExprKind::Local(id) if self.is_candidate(id) => Some(id),
            _ => None,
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

    /// `true` when `e` is `candidate[slot]` and the release of it empties that
    /// slot afterwards: `explicit_free` clears on the same predicate, whatever the
    /// array, and only a candidate is judged here.
    fn names_a_clearable_slot(&self, e: &HirExpr) -> bool {
        let HirExprKind::Index(slot) = &e.kind else {
            return false;
        };
        slot.names_a_stable_slot() && self.bare_candidate(&slot.receiver).is_some()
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

    /// The candidate a bare `Local` names an *object* of, through a laundering
    /// binding registered by [`HirVisit::visit_stmt`].
    fn alias_array(&self, e: &HirExpr) -> Option<LocalId> {
        match e.kind {
            HirExprKind::Local(id) => self.elem_alias.get(&id).copied(),
            _ => None,
        }
    }

    /// The slot a `return arr[i]` takes its object out of, `arr` a candidate:
    /// the walk empties the slot before the teardown (`walk::return_exit`), so
    /// the caller receives the object's one name.
    fn taken_out_slot<'e>(&self, value: &'e HirExpr) -> Option<&'e HirIndexExpr> {
        let taken = TakenElement::of(value)?;
        self.bare_candidate(&taken.slot.receiver)?;
        Some(taken.slot)
    }

    /// An element read the walk has cleared: only its index is examined, since
    /// the index may itself read another candidate (`a[b[0]]`).
    fn accept_borrowed_element(&mut self, idx: &HirExpr) {
        self.visit_expr(idx);
    }
}

impl HirVisit for Disqualifier<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        // A `return <candidate>` hands the walk's subject to the caller whole:
        // the buffer and the slots it holds leave together, and the caller's
        // own proof is what the producer verdict asks about. Every other return
        // expression is walked, so an element handed out through it still
        // disqualifies — except one stable object slot, which the walk takes
        // out of the buffer before the teardown.
        if let HirStmtKind::Return(Some(value)) = &stmt.kind {
            if let Some(slot) = self.taken_out_slot(value) {
                self.accept_borrowed_element(&slot.idx);
                return;
            }
        }
        if self.returns == Returns::HandOver {
            if let HirStmtKind::Return(Some(value)) = &stmt.kind {
                if self.bare_candidate(value).is_some() {
                    self.visit_ahead_of_name(value);
                    return;
                }
            }
        }
        match &stmt.kind {
            // A store in **statement** position discards its own value, so the
            // object it moves into the slot reaches nothing but the slot — the
            // only shape condition 1 clears. A store in value position hands the
            // pointer to a second consumer.
            HirStmtKind::Expression(e) => match self.element_store(e) {
                Some((id, a)) => self.note_discarded_store(id, a),
                None => match self.rebinds_to_acquired(e) {
                    Some((id, value)) => {
                        self.rebound.insert(id);
                        self.judge_taken_over(id, value);
                    }
                    None => self.visit_expr(e),
                },
            },

            // `let b = arr` — a second name of the buffer, judged in one group
            // with `arr` (`ArrayAliases`): its own appearances go through the
            // same rows.
            HirStmtKind::VariableDecl(d) if self.aliases.is_second_name(d.local) => {}

            // `let k = arr[i]` — register the object's second name and examine
            // only the index. The binding is not an exposure; what `k` is then
            // used for is, and every such use goes through the same rows.
            HirStmtKind::VariableDecl(d) => {
                match d.init.as_ref().and_then(|i| self.element_read(i)) {
                    Some((arr, idx)) => {
                        // A second name outlives a hand-over, and the callee
                        // then releases the object it names.
                        if self.own_args.may_hand_over() {
                            self.out.insert(arr);
                        }
                        self.elem_alias.insert(d.local, arr);
                        self.visit_expr(idx);
                    }
                    None => {
                        if let Some(init) = &d.init {
                            self.judge_taken_over(d.local, init);
                        }
                    }
                }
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

    /// A write target `arr[i] = …` is the store, not an exposure: the receiver
    /// is skipped and the index still walked. Condition 1 is checked on the
    /// `Assign` / `Compound` expression.
    fn visit_lvalue(&mut self, lvalue: &HirLValue) {
        if let HirLValue::Index { receiver, idx, .. } = lvalue {
            if self.bare_candidate(receiver).is_some() {
                self.visit_ahead_of_name(receiver);
                self.visit_expr(idx);
                return;
            }
        }
        // `arr[i][j] = v` writes a scalar into the buffer the slot holds.
        if let Some(through) = self.scalar_write_through_slot(lvalue) {
            self.accept_through_slot(through);
            return;
        }
        // `arr[i].f = v` writes one field of the element where it lies: the
        // element stays in its slot, and what the field held is that store's
        // own question.
        if let HirLValue::Field { receiver, .. } = lvalue {
            if let Some((_, idx)) = self.element_read(receiver) {
                self.accept_borrowed_element(idx);
                return;
            }
            if self.alias_array(receiver).is_some() {
                return;
            }
        }
        // Re-binding the array itself, or a laundering alias, makes the name
        // stand for storage this walk never examined. Checked on the lvalue
        // rather than per assignment form, so every present and future
        // assignment spelling is covered by construction.
        if let HirLValue::Local(id) = lvalue {
            if self.is_candidate(*id) {
                self.out.insert(*id);
            }
            if let Some(arr) = self.elem_alias.get(id).copied() {
                self.out.insert(arr);
            }
        }
        walk_hir_lvalue(self, lvalue);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        // The buffer itself leaving the scope, by whichever form of bare
        // appearance — argument, cast operand, field, returned value. Only a
        // position the table clears below can take that back.
        if let Some(id) = self.bare_candidate(expr) {
            self.out.insert(id);
            self.visit_ahead_of_name(expr);
            return;
        }

        // An element read in a position the table does not clear hands the
        // object somewhere this walk cannot follow.
        if let Some((arr, idx)) = self.element_read(expr) {
            self.out.insert(arr);
            self.visit_expr(idx);
            return;
        }

        // Same verdict for the object's second name.
        if let Some(arr) = self.alias_array(expr) {
            self.out.insert(arr);
            return;
        }

        // `arr[i][j]` / `arr[i].length` read a scalar through the slot's buffer.
        if let Some(through) = self.scalar_read_through_slot(expr) {
            self.accept_through_slot(through);
            return;
        }
        match &expr.kind {
            // `arr.length` reads the header, never a slot.
            HirExprKind::ArrayLen(l) if self.bare_candidate(&l.receiver).is_some() => {
                self.visit_ahead_of_name(&l.receiver);
            }

            // `arr[i].f` / `k.f` — the object stays in its slot and one field is
            // read. A projection is not a hand-over: an owned field value
            // belongs to the *object*, released by its destructor when the
            // per-slot walk runs it.
            HirExprKind::Field(fe) | HirExprKind::SafeField(fe) => {
                match self.element_read(&fe.receiver) {
                    Some((_, idx)) => self.accept_borrowed_element(idx),
                    None if self.alias_array(&fe.receiver).is_some() => {}
                    _ => walk_hir_expr(self, expr),
                }
            }
            HirExprKind::Call(call) => {
                for (i, arg) in call.args.iter().enumerate() {
                    let handed_over = self.bare_candidate(arg).is_some()
                        && self.own_args.hands_over(&call.target, i);
                    if handed_over || self.lends_the_whole_array(arg, &call.target, i) {
                        self.visit_ahead_of_name(arg);
                        continue;
                    }
                    match self.element_read(arg) {
                        // The cleared position: the callee's parameter is
                        // proven non-retaining, so it borrows the object for
                        // the call. This keeps `arr[i].play()` and
                        // `println(arr[i].name)` from disqualifying every real
                        // program — a method call's receiver is argument 0.
                        Some((_, idx)) if !self.callees.retains_arg(&call.target, i) => {
                            self.accept_borrowed_element(idx)
                        }
                        None if self.alias_array(arg).is_some()
                            && !self.callees.retains_arg(&call.target, i) => {}
                        _ => self.visit_expr(arg),
                    }
                }
            }

            // A store reached *here* sits in value position — a block tail, a
            // `return`, an operand — and an assignment's value is the pointer it
            // just parked in the slot, so whatever consumes it is a second
            // owner. The statement-position store was cleared in `visit_stmt`.
            //
            // A `Compound` (`arr[i] += x`) *reads* the old slot before storing,
            // an element read in an unexamined position however the result is
            // used.
            HirExprKind::Assign(assign) => {
                // `all = list();` on a binding declared without a value: that
                // store is where the buffer arrives, and its value is judged by
                // the producer verdict rather than as a rebinding of storage
                // this walk never examined.
                if let HirLValue::Local(id) = &assign.target {
                    if self.deferred.contains(id) && (self.acquires)(&assign.value) {
                        self.judge_taken_over(*id, &assign.value);
                        return;
                    }
                }
                if let Some((id, _)) = self.element_store(expr) {
                    self.out.insert(id);
                }
                walk_hir_expr(self, expr);
            }
            HirExprKind::Compound(c) => {
                if let HirLValue::Index { receiver, .. } = &c.target {
                    if let Some(id) = self.bare_candidate(receiver) {
                        self.out.insert(id);
                    }
                }
                walk_hir_expr(self, expr);
            }
            expr_kinds_without_row!() => walk_hir_expr(self, expr),
        }
    }
}
