//! Which local `T[]` buffers solely own the **objects** in their slots — or,
//! for a `T[][]`, the inner buffers.
//!
//! Entry: a function body as the author wrote it, before [`super`] inserts a
//! single cleanup, plus the callee facts the driver already holds. Exit: the set
//! of `LocalId` whose owned slots nothing else holds — the evidence
//! [`axle_hir_core::verdict::ArrayElementCleanup::classify_with_facts`] requires before naming
//! a `DtorThenFree`, and the `RefcountDec` / `WeakDec` it names for an
//! overwritten slot — and the `ValueDtor` a slot holding a struct owes, whether
//! the buffer is a `T[]` or a `T[N]` laid out in the frame.
//!
//! The kernel's release ledger guarantees one release per backing for
//! everything filed through it. A per-slot walk files nothing: it runs `__dtor`
//! and `libc::free` over each live slot at teardown, and a slot's pointer is a
//! runtime value no static claim names.
//!
//! So the arity has to come from the buffer instead: if nothing but this
//! binding can reach the objects its slots hold, this teardown is the only walk
//! that will ever visit them, and one walk releases each slot once. Two
//! bindings holding one object (`dst[0] = src[0]`, a `put(dst, src[0])` that
//! launders the pointer through a callee) is the shape that breaks it — two
//! frees on one address, in a program with no `unsafe`.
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
//! (`DtorThenFree`, a `TraitObject` dispatch, `FreeBuffer` for a `T[][]`, or
//! `FreeString` for the `string[]` an awaited join mints) follows from the
//! element type.

use std::collections::HashSet;

use axle_hir_core::ids::{LocalId, TypeId};
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirCallTarget, HirExpr, HirExprKind, SlotFill};
use axle_hir::program::{HirFunction, HirTypeDef};
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_function, walk_hir_stmt, HirVisit};

use axle_sema_facts::ownership::reclaim::{is_fresh_owned_alloc_with, FreshTemps};
use axle_sema_facts::ownership::retention::OwnershipFacts;

use crate::hir_analyses::memory::launch_result::AwaitedValues;
use crate::hir_passes::memory::drop_insertion::program::callee_returns::{
    CalleeReturns, TraitDispatch,
};
use crate::hir_passes::memory::drop_insertion::program::returns_fresh::ReturnedStorage;

use super::appearance_modes::{OwnArgs, Returns};
use super::array_aliases::ArrayAliases;
use super::deferred_buffer::deferred_acquired;
use super::elem_disqualifier::DisqualifyInputs;
use super::owned_array_producers::OwnedArrayProducers;
use super::slot_shapes::{
    has_per_slot_teardown, has_refcount_slot, holds_heap_class, holds_owned_buffers,
    InlineValueElements,
};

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
#[derive(Clone, Copy)]
pub(in super::super) struct ElementFacts<'a, 'b> {
    pub(in super::super) facts: &'a OwnershipFacts,
    pub(in super::super) returns_fresh: &'a [ReturnedStorage],
    /// The bodies a trait-typed call may run, so a trait call's verdict is the
    /// join over its declarers rather than an unresolved target.
    pub(in super::super) trait_dispatch: &'a TraitDispatch,
    pub(in super::super) has_dtor: &'a HashSet<TypeId>,
    /// Every type that names a trait: a `Trait` element owes a per-slot
    /// teardown too, dispatched on the slot's runtime tag.
    pub(in super::super) traits: &'a HashSet<TypeId>,
    pub(in super::super) awaited: &'a AwaitedValues<'b>,
    /// The callees whose returned array's
    /// slots they proved the caller owns.
    pub(in super::super) owned_arrays: &'a OwnedArrayProducers,
    /// The program's type table, to tell a heap class from a value type.
    pub(in super::super) types: &'a [(TypeId, HirTypeDef)],
    /// Every stdlib class whose value is a registry index rather than an
    /// address ([`axle_hir::program::HirProgram::stdlib_handle_classes`]). A slot of one
    /// is not a heap object and must not be freed.
    pub(in super::super) handle_classes: &'a HashSet<TypeId>,
    /// The locals of the body holding an allocation nothing else reads and that
    /// owe no release of their own (`clean_move_in_locals`): the one kind of
    /// local a literal may take over as a unique owner.
    pub(in super::super) clean_temps: &'a HashSet<u32>,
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
        // A `T[][]`'s slots are allocations as an object's are, and a producer
        // returning one hands its inner buffers over with it.
        let buffers = holds_owned_buffers(ty);
        match self.asked_of {
            AskedOf::TeardownArrays => {
                owns_objects
                    || has_refcount_slot(ty)
                    || heap_objects
                    || buffers
                    || InlineValueElements::of(ty, self.has_dtor, self.types).is_some()
            }
            AskedOf::ObjectArrays => owns_objects || heap_objects || buffers,
        }
    }

    /// Every local of `f` whose `T[]` slots hold objects — or, for an awaited
    /// join, owned strings — nothing else can reach.
    pub(in super::super) fn sole_object_owners(self, f: &HirFunction) -> HashSet<LocalId> {
        self.owners(f, Returns::Keep, &HashSet::new(), OwnArgs::Keep)
    }

    /// The same proof asked of a buffer `f` **returns**: a `return <local>`
    /// hands the buffer and its slots to the caller together, and it is the
    /// caller's walk the producer verdict is about.
    pub(in super::super) fn sole_object_owners_handed_over(
        self,
        f: &HirFunction,
    ) -> HashSet<LocalId> {
        self.owners(f, Returns::HandOver, &HashSet::new(), OwnArgs::Keep)
    }

    /// The proof over `f`, with `seeded` admitted as candidates whatever their
    /// declaration says — the bindings a parameter's proof stands in for it
    /// ([`super::param_elements`]) — and `own_args` saying whether handing a
    /// candidate whole to an `own` parameter is a departure or an exposure.
    pub(super) fn owners(
        self,
        f: &HirFunction,
        returns: Returns,
        seeded: &HashSet<LocalId>,
        own_args: OwnArgs<'_>,
    ) -> HashSet<LocalId> {
        let deferred = deferred_acquired(f, &|value| self.acquires_a_fresh_buffer(value));
        let mut candidate_set = candidates(f, &self, &deferred);
        candidate_set.extend(seeded.iter().copied());
        if candidate_set.is_empty() {
            return HashSet::new();
        }
        // The aliases are found from the arrays themselves, then join the set
        // so a store through one disqualifies the array it names.
        let aliases = ArrayAliases::of(f, &candidate_set);
        candidate_set.extend(aliases.names());
        let mut disqualified = DisqualifyInputs {
            candidates: &candidate_set,
            facts: &self,
            function: f,
            returns,
            deferred: &deferred,
            own_args,
            aliases: &aliases,
        }
        .disqualified();
        aliases.spread_over_groups(&mut disqualified);
        candidate_set.difference(&disqualified).copied().collect()
    }

    /// `true` when `value` is a buffer this scope acquired outright: an
    /// allocation made here, a call proven to hand back a fresh array whose live
    /// slots nobody else owns, or the block a literal lowers to — whose tail is
    /// the temp the literal filled, released by the binding that takes it over.
    /// The one question both a declaration and the store that fills a `null`
    /// binding ask.
    pub(in super::super) fn acquires_a_fresh_buffer(&self, value: &HirExpr) -> bool {
        self.allocates_fresh_buffer(value)
            || self.is_returned_by_a_producer(value)
            || self.block_tail_acquires(value)
    }

    /// `true` when `value` is what a producer returned, its slots the caller's:
    /// the result of a call, or of a launch awaited through whatever local kept
    /// its handle.
    pub(super) fn is_returned_by_a_producer(&self, value: &HirExpr) -> bool {
        let called = value.produced_by_call().is_some_and(|result| {
            self.owned_arrays
                .call_returns(&result.call.target, self.facts)
        });
        called
            || self
                .awaited
                .returned_by_only(value, |function| self.owned_arrays.contains(function))
    }

    /// `true` when `init` mints the buffer here — see [`candidates`] for the
    /// two buffer producers deliberately left out.
    ///
    /// An awaited join (`await Future::all(fs)`, `Future::all(fs).timeout(ms)`) mints its
    /// result array as it narrows the collected values, and each slot holds the
    /// value one child handed over when it settled — a value no other name
    /// reaches, the evidence a slot filled with `new` gives, when every child's
    /// launch is proven to hand its value over. A child whose target may return
    /// an alias fills a slot with an object its real owner still releases.
    pub(super) fn allocates_fresh_buffer(&self, init: &HirExpr) -> bool {
        match init.slot_fill() {
            SlotFill::ZeroedBuffer => true,
            SlotFill::Awaited => self.awaited.join_slots_owned(init),
            SlotFill::ArrayLiteral(elements) => elements
                .iter()
                .all(|elem| self.literal_element_is_unique(elem)),
            SlotFill::NewObject
            | SlotFill::Null
            | SlotFill::StructLiteral(_)
            | SlotFill::Call(_)
            | SlotFill::LocalRead(_)
            | SlotFill::ParamRead(_)
            | SlotFill::Other => false,
        }
    }

    /// Condition 1 for one element of a literal, which no later store row
    /// examines: fresh by its shape, a clean temp the literal takes over (a
    /// `Trait[]` literal binds no named buffer, so its elements arrive as
    /// the locals that were allocated for it), or the unnamed result of a call
    /// proven to hand its value over.
    fn literal_element_is_unique(&self, elem: &HirExpr) -> bool {
        match elem.slot_fill() {
            SlotFill::LocalRead(local) => self.clean_temps.contains(&local.0),
            SlotFill::Call(call) => self.call_hands_over(&call.target),
            SlotFill::NewObject
            | SlotFill::Null
            | SlotFill::StructLiteral(_)
            | SlotFill::ParamRead(_)
            | SlotFill::ZeroedBuffer
            | SlotFill::ArrayLiteral(_)
            | SlotFill::Awaited
            | SlotFill::Other => self.stores_fresh_object_shape(elem),
        }
    }

    /// The shape half of condition 1, for a value no callee verdict is needed
    /// to judge: an allocation made right here — an object, or the `new T[n]`
    /// a `T[][]` slot takes — the null a zeroed slot already holds, or a struct
    /// literal whose fields hold only storage obtained at that expression.
    ///
    /// A `new T[n]` is fresh only as the buffer itself: its own slots are null
    /// until written, and a slot of an array of arrays is the one type a buffer
    /// can be stored into.
    ///
    /// A `Call` is deliberately absent — it is accepted only in the appearance
    /// walk ([`super::elem_disqualifier`]), which holds the per-callee
    /// verdicts.
    pub(super) fn stores_fresh_object_shape(&self, value: &HirExpr) -> bool {
        match value.slot_fill() {
            SlotFill::NewObject | SlotFill::Null | SlotFill::ZeroedBuffer => true,
            SlotFill::StructLiteral(literal) => is_fresh_owned_alloc_with(literal, self),
            SlotFill::Call(_)
            | SlotFill::LocalRead(_)
            | SlotFill::ParamRead(_)
            | SlotFill::ArrayLiteral(_)
            | SlotFill::Awaited
            | SlotFill::Other => false,
        }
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

/// What a struct literal stored into a slot may hold and still be fresh. No
/// function is in hand here, so a field read through a temp is not followed:
/// that literal is refused and its array's slots stay unreleased.
impl FreshTemps for ElementFacts<'_, '_> {
    fn is_sole_use_fresh(&self, _local: u32) -> bool {
        false
    }

    fn owns_nothing(&self, ty: &HirType) -> bool {
        self.facts.store_holds_nothing(ty)
    }

    fn call_hands_over(&self, target: &HirCallTarget) -> bool {
        CalleeReturns {
            facts: self.facts,
            proven: self.returns_fresh,
            dispatch: self.trait_dispatch,
        }
        .hands_over(target)
    }
}

/// Condition 0 — **this scope acquired the buffer**, and its elements are a
/// class the per-slot walk releases: a destructor to run, a trait to dispatch
/// on, a heap allocation to free even though the class declares no destructor,
/// a struct whose fields hold storage, or an inner buffer of a `T[][]`.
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
                // A value-less binding (`var all : ProcInfo[];`) has no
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
