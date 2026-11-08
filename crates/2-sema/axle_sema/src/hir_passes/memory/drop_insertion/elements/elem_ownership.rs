//! Which local `T[]` buffers solely own the **objects** in their slots.
//!
//! Entry: a function body as the author wrote it, before [`super`] inserts a
//! single cleanup, plus the callee facts the driver already holds. Exit: the set
//! of `LocalId` whose owned slots nothing else holds — the evidence
//! [`axle_hir::ArrayElementCleanup::classify_with_facts`] requires before naming
//! a `DtorThenFree`, and the `RefcountDec` / `WeakDec` it names for an
//! overwritten slot.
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
//! one of the cleared positions [`super::elem_disqualifier`] lists. Enumerating
//! the leaking positions instead fails open on the position nobody thought of,
//! silently.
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

use std::collections::HashSet;

use axle_hir::visitor::{walk_hir_function, walk_hir_stmt, HirVisit};
use axle_hir::{
    ArraySize, HirExpr, HirExprKind, HirFunction, HirStmt, HirStmtKind, HirType, HirTypeDef,
    LocalId, TypeId,
};

use axle_hir_facts::ownership::retention::OwnershipFacts;
use axle_hir_facts::place::alias::peel_transparent;

use crate::hir_analyses::memory::launch_result::AwaitedValues;
use crate::hir_passes::memory::drop_insertion::program::callee_returns::TraitDispatch;
use crate::hir_passes::memory::drop_insertion::program::returns_fresh::ReturnedStorage;

use super::deferred_buffer::deferred_acquired;
use super::elem_disqualifier::{disqualify, Returns};
use super::owned_array_producers::call_returns;

/// What `T[]` bindings an element-ownership proof is asked about.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(in super::super) enum AskedOf {
    /// The arrays whose slots owe a per-slot release — the question a cleanup
    /// asks, and the only arrays it has anything to emit for.
    TeardownArrays,
    /// Every array of class objects. A producer verdict is about what its
    /// result can *name*, not about what a teardown would free: a result built
    /// over fresh objects names no operand's storage whether or not the element
    /// class has a destructor.
    ObjectArrays,
}

/// What the element-ownership proof reads besides the body.
///
/// `has_dtor` is the destructor registry and `traits` the trait set: together
/// they name the slots whose teardown dispatches, which is one half of "does
/// this slot owe a release". A heap class with no `drop()` owes one anyway, so
/// [`holds_heap_class`] is asked beside them. `awaited` says which joins hand
/// every child's value over.
pub(in super::super) struct ElementFacts<'a, 'b> {
    pub(in super::super) facts: &'a OwnershipFacts,
    pub(in super::super) returns_fresh: &'a [ReturnedStorage],
    /// The bodies a trait-typed call may run, so a trait call's verdict is the
    /// join over its implementers rather than an unresolved target.
    pub(in super::super) trait_dispatch: &'a TraitDispatch,
    pub(in super::super) has_dtor: &'a HashSet<TypeId>,
    /// Every type that names a trait: a `dyn Trait` element owes a per-slot
    /// teardown too, dispatched on the slot's runtime tag.
    pub(in super::super) traits: &'a HashSet<TypeId>,
    pub(in super::super) awaited: &'a AwaitedValues<'b>,
    /// `OwnedArrayProducers::verdicts` — the callees whose returned array's
    /// slots they proved the caller owns.
    pub(in super::super) owned_arrays: &'a [bool],
    /// The program's type table, to tell a heap class from a value type.
    pub(in super::super) types: &'a [(TypeId, HirTypeDef)],
    /// Every stdlib class whose value is a registry index rather than an
    /// address ([`axle_hir::HirProgram::stdlib_handle_classes`]). A slot of one
    /// is not a heap object and must not be freed.
    pub(in super::super) handle_classes: &'a HashSet<TypeId>,
    /// Which arrays the proof answers for.
    pub(in super::super) asked_of: AskedOf,
}

impl ElementFacts<'_, '_> {
    /// Whether the proof is asked about a binding declared `ty`.
    pub(in super::super) fn asked_about(&self, ty: &HirType) -> bool {
        let owns_objects = has_per_slot_teardown(ty, self.has_dtor, self.traits);
        // A heap class with no destructor owes a slot free all the same: its
        // objects are `new`'d allocations. `has_per_slot_teardown` is the
        // narrower destructor/trait question and stays so for its other reader.
        let heap_objects = holds_heap_class(ty, self.types, self.handle_classes);
        match self.asked_of {
            AskedOf::TeardownArrays => owns_objects || has_refcount_slot(ty) || heap_objects,
            AskedOf::ObjectArrays => owns_objects || heap_objects,
        }
    }

    /// Every local of `f` whose `T[]` slots hold objects — or, for an awaited
    /// join, owned strings — nothing else can reach.
    pub(in super::super) fn sole_object_owners(self, f: &HirFunction) -> HashSet<LocalId> {
        self.owners(f, Returns::Keep)
    }

    /// The same proof asked of a buffer `f` **returns**: a `return <local>`
    /// hands the buffer and its slots to the caller together, and it is the
    /// caller's walk the producer verdict is about.
    pub(in super::super) fn sole_object_owners_handed_over(
        self,
        f: &HirFunction,
    ) -> HashSet<LocalId> {
        self.owners(f, Returns::HandOver)
    }

    fn owners(self, f: &HirFunction, returns: Returns) -> HashSet<LocalId> {
        let deferred = deferred_acquired(f, &|value| self.acquires_a_fresh_buffer(value));
        let candidates = candidates(f, &self, &deferred);
        if candidates.is_empty() {
            return HashSet::new();
        }
        let disqualified = disqualify(&candidates, &self, f, returns, &deferred);
        candidates.difference(&disqualified).copied().collect()
    }

    /// `true` when `value` is a buffer this scope acquired outright: an
    /// allocation made here, a call proven to hand back a fresh array whose live
    /// slots nobody else owns, or the block a literal lowers to — whose tail is
    /// the temp the literal filled, released by the binding that takes it over.
    /// The one question both a declaration and the store that fills a `null`
    /// binding ask.
    pub(in super::super) fn acquires_a_fresh_buffer(&self, value: &HirExpr) -> bool {
        allocates_fresh_buffer(value, self.awaited)
            || call_returns_owned_array(value, self)
            || self.block_tail_acquires(value)
    }

    /// `true` when `value` is a block whose tail is a binding that block
    /// declares and fills with a buffer this scope acquired. An array literal
    /// lowers to exactly that (`{ let t = new P[n]; t[0] = new P(); t }`), and
    /// the temp owes no release of its own — the declaration it flows into
    /// takes the buffer over, which is why only that declaration's slot walk
    /// can free the objects.
    fn block_tail_acquires(&self, value: &HirExpr) -> bool {
        let HirExprKind::Block(block) = &value.kind else {
            return false;
        };
        let Some(tail) = &block.result else {
            return false;
        };
        let HirExprKind::Local(id) = &tail.kind else {
            return false;
        };
        block.stmts.iter().any(|stmt| {
            matches!(
                &stmt.kind,
                HirStmtKind::VariableDecl(decl)
                    if decl.local == *id
                        && decl
                            .init
                            .as_ref()
                            .is_some_and(|init| self.acquires_a_fresh_buffer(init))
            )
        })
    }
}

/// Condition 0 — **this scope acquired the buffer**, and its elements are a
/// class the per-slot walk releases: a destructor to run, a trait to dispatch
/// on, or a heap allocation to free even though the class declares no
/// destructor.
///
/// A buffer that arrives by any other route (a parameter, a field read, a
/// re-bind) holds objects somebody else filled in, and an alias has no stores of
/// its own — so a rule that only inspected stores would find nothing to object
/// to and pass it. A call result is accepted when its callee proved every return
/// hands back a fresh array whose live slots nobody else owns
/// ([`OwnedArrayProducers`](super::owned_array_producers::OwnedArrayProducers)):
/// the caller's walk is then their only release.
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
    element: &ElementFacts<'_, '_>,
    deferred: &HashSet<LocalId>,
) -> HashSet<LocalId> {
    let mut out = HashSet::new();
    let mut c = Candidates {
        element,
        deferred,
        out: &mut out,
    };
    walk_hir_function(&mut c, f);
    out
}

struct Candidates<'e, 'a, 'b> {
    element: &'e ElementFacts<'a, 'b>,
    /// The bindings whose value arrives by a store rather than the declaration
    /// — see [`deferred_acquired`].
    deferred: &'e HashSet<LocalId>,
    out: &'e mut HashSet<LocalId>,
}

impl HirVisit for Candidates<'_, '_, '_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(d) = &stmt.kind {
            let candidate = if !self.element.asked_about(&d.ty) {
                d.init.as_ref().is_some_and(|init| {
                    d.ty.is_dynamic_array()
                        && matches!(d.ty.array_element(), Some(HirType::String))
                        && self.element.awaited.join_slots_owned(init)
                })
            } else {
                // A value-less binding (`let mut all : ProcInfo[];`) has no
                // initialiser to read: the store that fills it is the evidence,
                // and `deferred` already holds the bindings every such store
                // clears.
                self.deferred.contains(&d.local)
                    || d.init
                        .as_ref()
                        .is_some_and(|init| self.element.acquires_a_fresh_buffer(init))
            };
            if candidate {
                self.out.insert(d.local);
            }
        }
        walk_hir_stmt(self, stmt);
    }
}

/// `true` when `init` is a call to a producer whose returned array's slots it
/// proved the caller owns.
fn call_returns_owned_array(init: &HirExpr, element: &ElementFacts<'_, '_>) -> bool {
    let HirExprKind::Call(call) = &peel_transparent(init).kind else {
        return false;
    };
    call_returns(element.owned_arrays, &call.target, element.facts)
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
pub(super) fn has_per_slot_teardown(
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

/// Whether a dynamic `T[]` of this declared type holds slots that owe a
/// refcount release — the `Shared<U>` / `Weak<U>` arrays.
///
/// They are not object owners ([`has_per_slot_teardown`] excludes them: a
/// decrement balances a count, it does not free storage), but they are still
/// **owned slots**: overwriting one must decrement what it held. The reclaim
/// proof is asked about them for that reason, and the same store-never-read
/// walk answers it.
fn has_refcount_slot(ty: &HirType) -> bool {
    let elem = match ty {
        HirType::Array {
            size: ArraySize::Dynamic,
            elem,
        } => elem.as_ref(),
        other => match other.peel_pointer() {
            Some(elem) => elem,
            None => return false,
        },
    };
    matches!(elem, HirType::HeapShared(_) | HirType::HeapWeak(_))
}

/// Whether a dynamic `T[]` of this declared type holds heap-class objects the
/// array would own — [`has_per_slot_teardown`] without the destructor
/// requirement. A struct or enum element is stored inline and is not one, and a
/// stdlib handle holds a registry index rather than an address.
fn holds_heap_class(
    ty: &HirType,
    types: &[(TypeId, HirTypeDef)],
    handle_classes: &HashSet<TypeId>,
) -> bool {
    let elem = match ty {
        HirType::Array {
            size: ArraySize::Dynamic,
            elem,
        } => elem.as_ref(),
        other => match other.peel_pointer() {
            Some(elem) => elem,
            None => return false,
        },
    };
    if matches!(elem, HirType::HeapShared(_) | HirType::HeapWeak(_)) {
        return false;
    }
    elem.peel_class_id()
        .is_some_and(|class| axle_hir::ty::is_heap_class(types, handle_classes, class))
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
pub(super) fn allocates_fresh_buffer(init: &HirExpr, awaited: &AwaitedValues<'_>) -> bool {
    match &peel_transparent(init).kind {
        // Every `new T[n]` is zeroed unless `unzeroed_alloc` proved a scalar
        // element written before any read, and an element that owns something
        // is never proven that way: its slots read null before the first store.
        // `alloc_routing` derives the tier from that stamp and runs after this
        // transform, so the stamp is not read here.
        HirExprKind::NewArray(_) => true,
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
/// A `Call` is deliberately absent — it is accepted only in the appearance walk
/// ([`super::elem_disqualifier`]), which holds the per-callee verdicts.
pub(super) fn stores_fresh_object_shape(value: &HirExpr) -> bool {
    matches!(
        peel_transparent(value).kind,
        HirExprKind::HeapAlloc(_)
            | HirExprKind::SharedAlloc(_)
            | HirExprKind::StackAlloc(_)
            | HirExprKind::ArenaAlloc(_)
            | HirExprKind::NullLiteral
    )
}
