//! The appearance walk behind [`super::elem_ownership`]: every way a candidate
//! buffer's objects can acquire a second owner.
//!
//! Deny by default: every appearance of a candidate disqualifies it unless it
//! is a statement-position `arr[i] = <fresh object>` store, an `arr.length`
//! read, an `arr[i]` field-receiver — read or written through — an `arr[i]`
//! argument of a proven non-retaining parameter, or an array of structs lent
//! whole to one (a `let k = arr[i]` is a second *name*, never a second owner).
//! Enumerating the leaking positions instead fails open on the position nobody
//! thought of, silently; asked this way round, a `return arr[i]`, an `obj.f =
//! arr[i]`, a `spawn take(arr)`, a future variant's shape are all just
//! appearances not in the allowlist.
//!
//! The statement-position qualifier matters: `arr[0] = new Node()` as a block
//! tail hands that object to whatever consumes the block while the slot keeps
//! it.
//!
//! Entry: the candidate set the ownership proof named, and the function body as
//! the author wrote it. Exit: the candidates disqualified — the complement is
//! the set whose slots this teardown alone releases.

use std::collections::{HashMap, HashSet};

use axle_hir::visitor::{
    walk_hir_expr, walk_hir_function, walk_hir_lvalue, walk_hir_stmt, HirVisit,
};
use axle_hir::{
    HirAssignExpr, HirCallTarget, HirExpr, HirExprKind, HirFunction, HirLValue, HirStmt,
    HirStmtKind, LocalId, SlotFill,
};

use crate::hir_passes::memory::drop_insertion::program::callee_returns::CalleeReturns;

use super::appearance_modes::{OwnArgs, Returns};
use super::elem_ownership::ElementFacts;

/// Every candidate `f`'s body disqualifies.
pub(in super::super) fn disqualify<'a>(
    candidates: &'a HashSet<LocalId>,
    facts: &ElementFacts<'_, '_>,
    f: &HirFunction,
    returns: Returns,
    deferred: &'a HashSet<LocalId>,
    own_args: OwnArgs<'a>,
) -> HashSet<LocalId> {
    let acquires = |value: &HirExpr| facts.acquires_a_fresh_buffer(value);
    let fresh_by_shape = |value: &HirExpr| facts.stores_fresh_object_shape(value);
    let mut d = Disqualifier {
        candidates,
        callees: CalleeReturns {
            facts: facts.facts,
            proven: facts.returns_fresh,
            dispatch: facts.trait_dispatch,
        },
        // The same question the candidate set asks: a `null` binding filled by
        // a store the producer verdict clears is an acquisition, not a
        // rebinding of storage this walk never examined.
        deferred,
        acquires: &acquires,
        fresh_by_shape: &fresh_by_shape,
        clean_temps: facts.clean_temps,
        returns,
        own_args,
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
    clean_temps: &'a HashSet<u32>,
    returns: Returns,
    own_args: OwnArgs<'a>,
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

    /// `true` when `e` is `candidate[slot]` and the release of it empties that
    /// slot afterwards — the same predicate `explicit_free` clears on.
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

    /// `Some((candidate, assign))` when `e` stores into one of this array's
    /// slots.
    fn element_store<'e>(&self, e: &'e HirExpr) -> Option<(LocalId, &'e HirAssignExpr)> {
        let HirExprKind::Assign(a) = &e.kind else {
            return None;
        };
        let HirLValue::Index { receiver, .. } = &a.target else {
            return None;
        };
        self.bare_candidate(receiver).map(|id| (id, a))
    }

    /// Condition 1: the object moved into the slot must be one nothing else
    /// owns — an allocation made here, a `null`, a struct literal over storage
    /// obtained at that expression, or a call whose every return path leaves
    /// the caller the sole owner (the same
    /// `ReturnedStorage::caller_solely_owns` verdict a `let` binding of that
    /// call is registered against).
    ///
    /// A clean temp counts too. In `let t = new Guard(); arr[i] = t;` lowering
    /// parks the producer in a name before the place that takes it over, so the
    /// store reads a `Local` and no longer says the object was fresh; one
    /// definition, an allocation, read nowhere but here says it. `let t =
    /// obj.field` is refused.
    fn stores_fresh_object(&self, value: &HirExpr) -> bool {
        match value.slot_fill() {
            SlotFill::LocalRead(local) => self.clean_temps.contains(&local.0),
            SlotFill::Call(call) => self.callees.hands_over(&call.target),
            SlotFill::NewObject
            | SlotFill::Null
            | SlotFill::StructLiteral(_)
            | SlotFill::ParamRead(_)
            | SlotFill::ZeroedBuffer
            | SlotFill::ArrayLiteral(_)
            | SlotFill::Awaited
            | SlotFill::Other => (self.fresh_by_shape)(value),
        }
    }

    /// `true` when `arg` hands a candidate's whole buffer to a parameter proven
    /// not to keep it, and the buffer's slots hold values
    /// ([`OwnershipFacts::slots_hold_values`](axle_hir_facts::ownership::retention::OwnershipFacts::slots_hold_values)).
    ///
    /// A struct leaves a slot only as a copy the callee wrote out, or as a
    /// value nothing proves fresh and which its receiver therefore does not
    /// release: the slots are still this buffer's alone when the call returns.
    /// An object slot is a pointer the callee can park, so an array of objects
    /// is not cleared here.
    fn lends_the_whole_array(
        &self,
        arg: &HirExpr,
        target: &HirCallTarget,
        position: usize,
    ) -> bool {
        self.bare_candidate(arg).is_some()
            && self.callees.facts.slots_hold_values(&arg.ty)
            && !self.callees.retains_arg(target, position)
    }

    /// The candidate `e` re-binds, in statement position, to a buffer this
    /// scope acquired. Every value the name ever holds is then a buffer whose
    /// slots the rows judge alike, and the displaced one is released at the
    /// store by the same per-slot walk. A binding filled by a store
    /// ([`Self::deferred`]) has nothing to displace and is not one of these.
    fn rebinds_to_acquired<'e>(&self, e: &'e HirExpr) -> Option<(LocalId, &'e HirExpr)> {
        let HirExprKind::Assign(a) = &e.kind else {
            return None;
        };
        let HirLValue::Local(id) = &a.target else {
            return None;
        };
        let rebinds =
            self.is_candidate(*id) && !self.deferred.contains(id) && (self.acquires)(&a.value);
        rebinds.then_some((*id, &a.value))
    }

    /// A store whose own value goes nowhere: check condition 1, then walk the
    /// index and the value so a candidate read inside either is still seen.
    fn note_discarded_store(&mut self, id: LocalId, a: &HirAssignExpr) {
        if !self.stores_fresh_object(&a.value) {
            self.out.insert(id);
        }
        if let HirLValue::Index { idx, .. } = &a.target {
            self.visit_expr(idx);
        }
        self.visit_expr(&a.value);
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
        // disqualifies.
        if self.returns == Returns::HandOver {
            if let HirStmtKind::Return(Some(value)) = &stmt.kind {
                if self.bare_candidate(value).is_some() {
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
                        self.visit_expr(value);
                    }
                    None => self.visit_expr(e),
                },
            },

            // `let k = arr[i]` — register the object's second name and examine
            // only the index. The binding is not an exposure; what `k` is then
            // used for is, and every such use goes through the same rows.
            HirStmtKind::VariableDecl(d) => {
                match d.init.as_ref().and_then(|i| self.element_read(i)) {
                    Some((arr, idx)) => {
                        // A second name outlives a hand-over, and the callee
                        // then releases the object it names.
                        if matches!(self.own_args, OwnArgs::HandOver(_)) {
                            self.out.insert(arr);
                        }
                        self.elem_alias.insert(d.local, arr);
                        self.visit_expr(idx);
                    }
                    None => walk_hir_stmt(self, stmt),
                }
            }

            // A hand `drop arr` is the teardown itself: it withholds the
            // scope-exit release, so the walk it lowers to is the only one that
            // visits the slots. It names the buffer, not an element.
            HirStmtKind::Free(operand) if self.bare_candidate(operand).is_some() => {}

            // A hand `drop arr[i]` empties its slot, so the array's own walk
            // finds nothing there and still visits the siblings.
            HirStmtKind::Free(operand) if self.names_a_clearable_slot(operand) => {}
            _ => walk_hir_stmt(self, stmt),
        }
    }

    /// A write target `arr[i] = …` is the store, not an exposure: the receiver
    /// is skipped and the index still walked. Condition 1 is checked on the
    /// `Assign` / `Compound` expression.
    fn visit_lvalue(&mut self, lvalue: &HirLValue) {
        if let HirLValue::Index { receiver, idx, .. } = lvalue {
            if self.bare_candidate(receiver).is_some() {
                self.visit_expr(idx);
                return;
            }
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
        match &expr.kind {
            // `arr.length` reads the header, never a slot.
            HirExprKind::ArrayLen(l) if self.bare_candidate(&l.receiver).is_some() => {}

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
                    if self.lends_the_whole_array(arg, &call.target, i) {
                        continue;
                    }
                    if self.bare_candidate(arg).is_some()
                        && self.own_args.hands_over(&call.target, i)
                    {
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
                        self.visit_expr(&assign.value);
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
            _ => walk_hir_expr(self, expr),
        }
    }
}

#[cfg(test)]
#[path = "elem_disqualifier_tests.rs"]
mod tests;
