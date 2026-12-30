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

use axle_hir_core::ids::LocalId;
use axle_hir_core::ty::HirType;

use axle_hir::expr::{BufferFill, HirExpr, HirExprKind};
use axle_hir::program::HirFunction;
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_function, walk_hir_stmt, HirVisit};

use axle_sema_facts::ownership::clean_move_ins::CleanMoveIns;

use crate::hir_analyses::memory::launch_result::ResultProofs;
use crate::hir_passes::memory::drop_insertion::program::callee_returns::CalleeReturns;
use crate::hir_passes::memory::slot_tables::SlotTables;

use super::appearance_modes::{OwnArgs, Returns};
use super::array_aliases::ArrayAliases;
use super::body_values::BodyValues;
use super::deferred_buffer::deferred_acquired;
use super::elem_disqualifier::DisqualifyInputs;
use super::lent_array_params::LentArrayParams;
use super::owned_array_producers::OwnedArrayProducers;
use super::slot_shapes::AskedOf;
use super::slot_values::SlotValues;

/// The program's tables every element-ownership proof reads, whichever body it
/// is asked about.
#[derive(Clone, Copy)]
pub(in super::super) struct ElementTables<'a> {
    pub(in super::super) callees: CalleeReturns<'a>,
    pub(in super::super) slots: SlotTables<'a>,
    /// The clean move-in temps of every body, as the author wrote it.
    pub(in super::super) clean_move_ins: &'a CleanMoveIns,
    pub(in super::super) results: ResultProofs<'a>,
    /// The borrowed array parameters whose body parks no object of the array.
    pub(in super::super) lent_arrays: &'a LentArrayParams,
}

impl<'a> ElementTables<'a> {
    /// The proof over `f`, whose own values the caller has read.
    pub(super) fn element_facts<'f>(
        &self,
        f: &HirFunction,
        values: &'f BodyValues<'a>,
        owned_arrays: &'f OwnedArrayProducers,
        asked_of: AskedOf,
    ) -> ElementFacts<'f, 'a>
    where
        'a: 'f,
    {
        ElementFacts {
            callees: self.callees,
            slots: self.slots,
            values,
            owned_arrays,
            clean_temps: self.clean_move_ins.in_body(f),
            lent_arrays: self.lent_arrays,
            asked_of,
        }
    }
}

/// What the element-ownership proof reads besides the body.
#[derive(Clone, Copy)]
pub(in super::super) struct ElementFacts<'a, 'b> {
    /// What each call hands its caller, and the callee conventions behind it.
    pub(in super::super) callees: CalleeReturns<'a>,
    /// Which slots owe a release, by their declared type.
    pub(in super::super) slots: SlotTables<'a>,
    /// What the body awaits, and which of its parameters it may give away.
    pub(in super::super) values: &'a BodyValues<'b>,
    /// The callees whose returned array's
    /// slots they proved the caller owns.
    pub(in super::super) owned_arrays: &'a OwnedArrayProducers,
    /// The locals of the body holding an allocation nothing else reads and that
    /// owe no release of their own (`clean_move_in_locals`): the one kind of
    /// local a literal may take over as a unique owner.
    pub(in super::super) clean_temps: &'a HashSet<LocalId>,
    /// The parameters an array is lent to and keeps its objects.
    pub(in super::super) lent_arrays: &'a LentArrayParams,
    /// Which arrays the proof answers for.
    pub(in super::super) asked_of: AskedOf,
}

impl ElementFacts<'_, '_> {
    /// Whether the proof is asked about a binding declared `ty`.
    fn asked_about(&self, ty: &HirType) -> bool {
        self.slots.covers(self.asked_of, ty)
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
        candidate_set.extend(aliases.second_names());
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
                .call_returns(&result.call.target, self.callees.facts)
        });
        called
            || self
                .values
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
        match init.buffer_fill() {
            BufferFill::Zeroed => true,
            BufferFill::Awaited => self.values.awaited.join_slots_owned(init),
            BufferFill::Literal(elements) => {
                let slots = self.slot_values();
                elements.iter().all(|element| slots.moves_in(element))
            }
            BufferFill::LocalRead(_) | BufferFill::ParamRead(_) | BufferFill::Other => false,
        }
    }

    /// What the slots of this body's arrays may take over. A literal is asked of its
    /// elements here, since no store writes them.
    pub(super) fn slot_values(&self) -> SlotValues<'_> {
        SlotValues::of(self.callees, self.clean_temps, self.values.own_params.ids())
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
                        && self.element.values.awaited.join_slots_owned(init)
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
