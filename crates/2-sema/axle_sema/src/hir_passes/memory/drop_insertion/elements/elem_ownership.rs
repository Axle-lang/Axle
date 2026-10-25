//! Which local `T[]` buffers solely own the **objects** in their slots.
//!
//! Entry: a function body as the author wrote it, before [`super`] inserts a
//! single cleanup, plus the callee facts the driver already holds. Exit: the set
//! of `LocalId` whose owned-class slots nothing else holds — the evidence
//! [`axle_hir::ArrayElementCleanup::classify`] requires before naming a
//! `DtorThenFree`.
//!
//! The kernel's release ledger guarantees one release per backing for everything
//! filed through it. A per-slot walk files nothing: it runs `__dtor` and
//! `libc::free` over each live slot at teardown, and a slot's pointer is a
//! runtime value no static claim names. So the arity has to come from the buffer
//! instead: if nothing but this binding can reach the objects its slots hold,
//! this teardown is the only walk that will ever visit them, and one walk
//! releases each slot once. Two bindings holding one object (`dst[0] = src[0]`,
//! a `put(dst, src[0])` that launders the pointer through a callee) is the shape
//! that breaks it — two frees on one address, in a program with no `unsafe`.
//!
//! Deny by default: every appearance of a candidate disqualifies it unless it is
//! a statement-position `arr[i] = <fresh object>` store, an `arr.length` read, an
//! `arr[i]` field-receiver, or an `arr[i]` argument of a proven non-retaining
//! parameter (a `let k = arr[i]` is a second *name*, never a second owner).
//! Enumerating the leaking positions instead fails open on the position nobody
//! thought of, silently; asked this way round, a `return arr[i]`, an
//! `obj.f = arr[i]`, a `spawn take(arr)`, a future variant's shape are all just
//! appearances not in the allowlist. The statement-position qualifier matters:
//! `arr[0] = new Node()` as a block tail hands that object to whatever consumes
//! the block while the slot keeps it.
//!
//! Conservative towards **leaking**: a disqualified buffer is freed with its
//! slots abandoned — memory-safe, visible only as RSS. Nothing here reports a
//! diagnostic; a leak is not an error, and the visible half of the same shape is
//! E0526's.
//!
//! The set is `ArrayElementCleanup::classify_with`'s evidence, not a decision
//! of its own: this pass names the qualifying bindings, and the release shape
//! (`DtorThenFree`, a `TraitObject` dispatch, or `FreeString` for the
//! `string[]` an awaited join mints) follows from the element type.

use std::collections::{HashMap, HashSet};

use axle_hir::visitor::{
    walk_hir_expr, walk_hir_function, walk_hir_lvalue, walk_hir_stmt, HirVisit,
};
use axle_hir::{
    ArraySize, HirAssignExpr, HirExpr, HirExprKind, HirFunction, HirLValue, HirStmt, HirStmtKind,
    HirType, LocalId, TypeId,
};

use axle_hir_facts::ownership::reclaim::{arg_is_moved, clean_move_in_locals};
use axle_hir_facts::ownership::retention::OwnershipFacts;
use axle_hir_facts::place::alias::peel_transparent;

use crate::hir_analyses::memory::launch_result::AwaitedValues;
use crate::hir_passes::memory::drop_insertion::program::returns_fresh::ReturnedStorage;

/// What the element-ownership proof reads besides the body.
///
/// `has_dtor` is the destructor registry: an element class without one owes no
/// per-slot release, so asking about it costs a walk and buys nothing.
/// `awaited` says which joins hand every child's value over.
pub(in super::super) struct ElementFacts<'a, 'b> {
    pub(in super::super) facts: &'a OwnershipFacts,
    pub(in super::super) returns_fresh: &'a [ReturnedStorage],
    pub(in super::super) has_dtor: &'a HashSet<TypeId>,
    /// Every type that names a trait: a `dyn Trait` element owes a per-slot
    /// teardown too, dispatched on the slot's runtime tag.
    pub(in super::super) traits: &'a HashSet<TypeId>,
    pub(in super::super) awaited: &'a AwaitedValues<'b>,
}

impl ElementFacts<'_, '_> {
    /// Every local of `f` whose `T[]` slots hold objects — or, for an awaited
    /// join, owned strings — nothing else can reach.
    pub(in super::super) fn sole_object_owners(self, f: &HirFunction) -> HashSet<LocalId> {
        let candidates = candidates(f, self.has_dtor, self.traits, self.awaited);
        if candidates.is_empty() {
            return HashSet::new();
        }
        let mut d = Disqualifier {
            candidates: &candidates,
            facts: self.facts,
            returns_fresh: self.returns_fresh,
            clean_temps: clean_move_in_locals(f, self.facts),
            out: HashSet::new(),
            elem_alias: HashMap::new(),
        };
        walk_hir_function(&mut d, f);
        candidates.difference(&d.out).copied().collect()
    }
}

/// Condition 0 — **this scope allocated the buffer**, and its elements are a
/// class whose destructor the per-slot walk would run.
///
/// A buffer that arrives by any other route (a parameter, a field read, a call
/// result, a re-bind) holds objects somebody else filled in, and an alias has
/// no stores of its own — so a rule that only inspected stores would find
/// nothing to object to and pass it.
///
/// `ArrayRepeat` is not an allocation this condition accepts even though it
/// mints a buffer: it writes **one** value into every slot, so the slots are N
/// names for one object and a per-slot walk frees it N times. `ArrayConcat`
/// copies element pointers out of two source arrays, which is the same
/// aliasing one level removed.
///
/// A `string[]` is a candidate through an awaited join alone: its other
/// producers are `ffi_string_ownership`'s array half, which runs once this
/// pass has emitted the release it upgrades.
fn candidates(
    f: &HirFunction,
    has_dtor: &HashSet<TypeId>,
    traits: &HashSet<TypeId>,
    awaited: &AwaitedValues<'_>,
) -> HashSet<LocalId> {
    let mut out = HashSet::new();
    let mut c = Candidates {
        has_dtor,
        traits,
        awaited,
        out: &mut out,
    };
    walk_hir_function(&mut c, f);
    out
}

struct Candidates<'a> {
    has_dtor: &'a HashSet<TypeId>,
    traits: &'a HashSet<TypeId>,
    awaited: &'a AwaitedValues<'a>,
    out: &'a mut HashSet<LocalId>,
}

impl HirVisit for Candidates<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(d) = &stmt.kind {
            if let Some(init) = d.init.as_ref() {
                let candidate = if has_per_slot_teardown(&d.ty, self.has_dtor, self.traits) {
                    allocates_fresh_buffer(init, self.awaited)
                } else {
                    d.ty.is_dynamic_array()
                        && matches!(d.ty.array_element(), Some(HirType::String))
                        && self.awaited.join_slots_owned(init)
                };
                if candidate {
                    self.out.insert(d.local);
                }
            }
        }
        walk_hir_stmt(self, stmt);
    }
}

/// Whether a dynamic `T[]` of this declared type owes a per-slot teardown.
///
/// Two element shapes answer yes: a class with a destructor (the walk runs it,
/// then frees the object) and a trait (the walk dispatches on the slot's
/// `__type_id` and runs the concrete class's teardown).
///
/// `peel_pointer` covers the `HeapOwned<elem>` spelling a buffer local takes
/// once the allocation has been routed, which is the same peel `emit_dec`
/// applies before it classifies.
fn has_per_slot_teardown(
    ty: &HirType,
    has_dtor: &HashSet<TypeId>,
    traits: &HashSet<TypeId>,
) -> bool {
    let elem = match ty {
        HirType::Array {
            size: ArraySize::Dynamic,
            elem,
        } => elem.as_ref(),
        other => {
            let Some(elem) = other.peel_pointer() else {
                return false;
            };
            elem
        }
    };
    // `Shared<U>` and `Weak<U>` slots are refcount arithmetic, not releases,
    // and `classify` routes them before it ever asks about ownership.
    if matches!(elem, HirType::HeapShared(_) | HirType::HeapWeak(_)) {
        return false;
    }
    elem.peel_class_id()
        .is_some_and(|c| has_dtor.contains(&c) || traits.contains(&c))
}

/// `true` when `init` mints the buffer here — see [`candidates`] for the two
/// buffer producers deliberately left out.
///
/// An awaited join (`await all fs`, `Async::all(fs).timeout(ms)`) mints its
/// result array as it narrows the collected values, and each slot holds the
/// value one child handed over when it settled — a value no other name
/// reaches, the evidence a slot filled with `new` gives, when every child's
/// launch is proven to hand its value over. A child whose target may return
/// an alias fills a slot with an object its real owner still releases.
fn allocates_fresh_buffer(init: &HirExpr, awaited: &AwaitedValues<'_>) -> bool {
    match &peel_transparent(init).kind {
        HirExprKind::MallocArray(_) => true,
        HirExprKind::Await(_) | HirExprKind::AwaitTimeout(_) => awaited.join_slots_owned(init),
        // A literal fills its slots at construction, so each element
        // expression is a store and answers the same question a later
        // `arr[i] = …` does.
        HirExprKind::ArrayInit(elems) => elems.iter().all(stores_fresh_object_shape),
        HirExprKind::HeapArrayInit { elements, .. } => {
            elements.iter().all(stores_fresh_object_shape)
        }
        _ => false,
    }
}

/// The shape half of condition 1, for a value no callee verdict is needed to
/// judge: an allocation made right here, or the null a zeroed slot already
/// holds.
///
/// A `Call` is deliberately absent — it is accepted only in
/// [`Disqualifier::stores_fresh_object`], which holds the per-callee verdicts.
fn stores_fresh_object_shape(value: &HirExpr) -> bool {
    matches!(
        peel_transparent(value).kind,
        HirExprKind::HeapAlloc(_)
            | HirExprKind::StackAlloc(_)
            | HirExprKind::ArenaAlloc(_)
            | HirExprKind::NullLiteral
    )
}

struct Disqualifier<'a> {
    candidates: &'a HashSet<LocalId>,
    facts: &'a OwnershipFacts,
    returns_fresh: &'a [ReturnedStorage],
    /// Locals holding a value this body allocated, that nothing else reads and
    /// that owes no release of its own — [`clean_move_in_locals`], the same
    /// verdict `field_plan` uses to decide whether a store into an owned
    /// field takes over a unique owner.
    clean_temps: HashSet<u32>,
    out: HashSet<LocalId>,
    /// Locals bound to a candidate's element read (`let k = arr[i]`) → the
    /// array whose object they name. A second name, never a second owner: every
    /// appearance of the alias is judged by the same rows as `arr[i]` itself.
    elem_alias: HashMap<LocalId, LocalId>,
}

impl Disqualifier<'_> {
    fn is_candidate(&self, id: LocalId) -> bool {
        self.candidates.contains(&id)
    }

    /// The candidate a bare `Local` names, if any.
    fn bare_candidate(&self, e: &HirExpr) -> Option<LocalId> {
        match peel_transparent(e).kind {
            HirExprKind::Local(id) if self.is_candidate(id) => Some(id),
            _ => None,
        }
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
    /// owns — an allocation made here, a `null`, or a call whose every return
    /// path leaves the caller the sole owner (the same
    /// [`ReturnedStorage::caller_solely_owns`] verdict a `let` binding of that
    /// call is registered against).
    fn stores_fresh_object(&self, value: &HirExpr) -> bool {
        let v = peel_transparent(value);
        if stores_fresh_object_shape(v) {
            return true;
        }
        // `let t = new Guard(); arr[i] = t;` — lowering parks a producer in a
        // name before the place that takes it over, so the store reads a
        // `Local` and no longer says the object was fresh. A clean temp — one
        // definition, an allocation, read nowhere but here — says it; `let t =
        // obj.field` is refused.
        if let HirExprKind::Local(id) = v.kind {
            return self.clean_temps.contains(&id.0);
        }
        let HirExprKind::Call(call) = &v.kind else {
            return false;
        };
        self.facts
            .resolve(&call.target)
            .and_then(|fid| self.returns_fresh.get(fid as usize))
            .is_some_and(|s: &ReturnedStorage| s.caller_solely_owns())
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
        match &stmt.kind {
            // A store in **statement** position discards its own value, so the
            // object it moves into the slot reaches nothing but the slot — the
            // only shape condition 1 clears. A store in value position hands the
            // pointer to a second consumer.
            HirStmtKind::Expression(e) => match self.element_store(e) {
                Some((id, a)) => self.note_discarded_store(id, a),
                None => self.visit_expr(e),
            },
            // `let k = arr[i]` — register the object's second name and examine
            // only the index. The binding is not an exposure; what `k` is then
            // used for is, and every such use goes through the same rows.
            HirStmtKind::VariableDecl(d) => {
                match d.init.as_ref().and_then(|i| self.element_read(i)) {
                    Some((arr, idx)) => {
                        self.elem_alias.insert(d.local, arr);
                        self.visit_expr(idx);
                    }
                    None => walk_hir_stmt(self, stmt),
                }
            }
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
            HirExprKind::Field(fe) => match self.element_read(&fe.receiver) {
                Some((_, idx)) => self.accept_borrowed_element(idx),
                None if self.alias_array(&fe.receiver).is_some() => {}
                _ => walk_hir_expr(self, expr),
            },
            HirExprKind::SafeField(fe) => match self.element_read(&fe.receiver) {
                Some((_, idx)) => self.accept_borrowed_element(idx),
                None if self.alias_array(&fe.receiver).is_some() => {}
                _ => walk_hir_expr(self, expr),
            },
            HirExprKind::Call(call) => {
                for (i, arg) in call.args.iter().enumerate() {
                    match self.element_read(arg) {
                        // The cleared position: the callee's parameter is
                        // proven non-retaining, so it borrows the object for
                        // the call. This keeps `arr[i].play()` and
                        // `println(arr[i].name)` from disqualifying every real
                        // program — a method call's receiver is argument 0.
                        Some((_, idx)) if !arg_is_moved(self.facts, &call.target, i) => {
                            self.accept_borrowed_element(idx)
                        }
                        None if self.alias_array(arg).is_some()
                            && !arg_is_moved(self.facts, &call.target, i) => {}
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
            HirExprKind::Assign(_) => {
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
