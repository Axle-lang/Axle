//! The per-function cleanup walker: the state one body's rewrite carries.
//!
//! # Pipeline role
//!
//! [`Walker`] is the carrier every lowering step in this pass threads through —
//! the scope stack it pushes and pops, the program-level tables it reads, and
//! the [`axle_sema_ownership::ledger::ReleaseLedger`] that arbitrates who
//! releases what. The steps themselves live in sibling modules
//! (`walk::stmt`, `walk::decl`, `walk::emit_dec`, `fields::field_store`, …)
//! as inherent `impl Walker` blocks; what is here is the state, and
//! `walk::rewrite` is the block walk that owns the scope stack's balance.
//! `walk::for_function` builds one.
//!
//! # Entry / exit invariants
//!
//! Entry: every table borrowed here is already frozen for the walk — the facts
//! were computed under a shared borrow in `driver` before any body was
//! rewritten. Exit: the scope stack is empty again, every frame pushed by
//! `rewrite_block` having been popped by `finalize_block_tail`, and every
//! release this body owes has been filed against a backing exactly once.

use std::collections::{HashMap, HashSet};

use axle_diagnostics::Span;
use axle_hir_core::ids::{CleanupSetId, FunctionId, HirNodeId, LocalId, ParamId};
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{MachineForm, PointerNullability};

use axle_hir::build::NodeBuilder;
use axle_hir::expr::UnwindCleanups;
use axle_hir::program::NodeIdAllocator;
use axle_hir::stmt::HirStmt;

use axle_sema_facts::ownership::index_only::IndexOnlyLocals;
use axle_sema_ownership::exits::ExitFrames;
use axle_sema_ownership::ledger::ReleaseLedger;
use axle_sema_ownership::reach::Reach;

use super::carried_fields::NamedFieldStores;
use crate::error::SemanticError;
use crate::hir_analyses::memory::launch_result::AwaitedValues;
use crate::hir_passes::memory::drop_insertion::bindings::departing::{
    DepartingLocals, DepartureWatch,
};
use crate::hir_passes::memory::drop_insertion::bindings::departure_kinds::BodyDepartures;
use crate::hir_passes::memory::drop_insertion::bindings::drop_flags::DropFlags;
use crate::hir_passes::memory::drop_insertion::bindings::hand_release::{
    DroppedLocals, HandRelease,
};
use crate::hir_passes::memory::drop_insertion::bindings::null_start::NullStarts;
use crate::hir_passes::memory::drop_insertion::bindings::read_past_store::PartHolder;
use crate::hir_passes::memory::drop_insertion::bindings::sole_use_temps;
use crate::hir_passes::memory::drop_insertion::decision::table::SiteDecisions;
use crate::hir_passes::memory::drop_insertion::elements::element_reclaim::LocalElementOwners;
use crate::hir_passes::memory::drop_insertion::fields::store_rule::FieldStoreRule;
use crate::hir_passes::memory::drop_insertion::fields::taken_field::TakenFields;
use crate::hir_passes::memory::drop_insertion::fields::written_fields::WrittenFields;
use crate::hir_passes::memory::drop_insertion::handles::stores::HandleStores;
use crate::hir_passes::memory::drop_insertion::ledger::release::{
    Backed, FieldReaders, ReleasePlan, Withheld,
};
use crate::hir_passes::memory::drop_insertion::ledger::scope::{CleanupEntry, ScopeSerial};
use crate::hir_passes::memory::drop_insertion::position::BlockPosition;
use crate::hir_passes::memory::drop_insertion::program::closure_env::ClosureEnvDrop;
use crate::hir_passes::memory::drop_insertion::program::collectors::RootedField;
use crate::hir_passes::memory::drop_insertion::program::program_tables::ProgramTables;
use crate::hir_passes::memory::drop_insertion::reclaim::string_reclaim::StringAccumulators;
use crate::hir_passes::memory::drop_insertion::reclaim::turns::leaving::LeavingValues;
use crate::hir_passes::memory::drop_insertion::unwind::still_owned::StillOwned;
use crate::hir_passes::memory::drop_insertion::unwind::unwind_reach::TryFrame;
use crate::hir_passes::LocalMinter;

/// Whether the code being walked is replayed by an unwind edge.
///
/// A raise there replaces the exception in flight, and its own edge releases
/// what is still owned without running the deferred bodies left: a list that
/// carried them would carry, for each of their raising sites, the bodies left
/// after those, and double with every `defer` of the frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Unwinding {
    /// The code runs where control reaches it.
    NotStarted,
    /// The code is part of the list an edge replays.
    Underway,
}

pub(in super::super) struct Walker<'a> {
    /// The program-wide tables the pass computed once: the facts every body
    /// is read against, borrowed here rather than copied field by field.
    pub(in super::super) tables: ProgramTables<'a>,
    pub(in super::super) ids: &'a mut NodeIdAllocator,
    /// The receiver's parameter id, when this function has one — what makes
    /// `self` resolve to the same [`Backed::Param`] name as the parameter it
    /// is. `None` for a free function, where `SelfExpr` cannot appear.
    pub(in super::super) self_param: Option<ParamId>,
    /// The entry bindings minted for the `own` parameters this scope is the
    /// sole owner of — see [`Self::enter_body`].
    ///
    /// `file_object_release` reads it: an object reaching it through
    /// one of these carries a provenance the initialiser's *shape* cannot show,
    /// a bare parameter being neither an allocation nor a call.
    pub(in super::super) adopted_params: HashSet<LocalId>,
    /// The entry bindings minted for the borrowed parameters the body
    /// overwrites (`bindings::caller_owned_params`). Each starts on the
    /// caller's backing; a store this body owns moves it onto one of its own.
    pub(in super::super) caller_owned_entries: HashSet<LocalId>,
    /// The frames of the blocks the walk is inside, the loop bodies and `try`
    /// bodies it is under, and what each way out of them runs.
    ///
    /// Each entry stores the local id alone: the release *shape* is resolved at
    /// emit time from `local_tys` and the plan the ledger holds, and whether
    /// the entry still owes anything at all is the ledger's answer too. Nothing
    /// is filed here except through `register_cleanup*`, and nothing leaves
    /// except through [`Self::drop_scope_entry`] — the doors that keep this
    /// order and the ledger saying the same thing about who releases what.
    ///
    /// A `try` is entered with the classes it receives: an exception it
    /// receives is handled in this frame, so the site releases only what the
    /// `try` body registered and the handler reads the rest; one no `try`
    /// receives leaves the function and releases every frame
    /// (`unwind::unwind_reach`).
    pub(in super::super) exits: ExitFrames<CleanupEntry, TryFrame>,
    /// The position of the block `rewrite_block` is about to enter — see
    /// [`BlockPosition`]. Read and reset at that entry, so a block nested in a
    /// statement position never inherits the value position of the one around it.
    pub(in super::super) block_position: BlockPosition,
    /// `LocalId → type` lookup used by `emit_dec` to pick each binding's cleanup shape.
    ///
    /// A map (not a `Vec`) so the emit-time lookup is O(1) rather than a linear
    /// scan per dec (O(n²) over a function's decs).
    pub(in super::super) local_tys: HashMap<LocalId, HirType>,
    /// `LocalId → nullability` stamped by `local_nullability`, so a scope-exit
    /// dec keeps the null guard its co-owning inc kept.
    pub(super) local_nullability: HashMap<LocalId, PointerNullability>,
    /// The bindings `refcount_balance` stamped `refcount_pair_is_net_zero`: an
    /// alias of an enclosing binding that nothing hands on, which owes no
    /// release because it took no share.
    ///
    /// Read off the stamp rather than recomputed — that pass runs before the
    /// `first_store` fold above, so the two see different bodies and a
    /// recomputation could take the dec without the inc.
    pub(super) net_zero_pairs: HashSet<LocalId>,
    /// What each of those aliases reads through, so an exit that reads one also
    /// reads the binding whose release would free it — see
    /// [`Self::reads_through`].
    pub(in super::super) net_zero_sources: Reach<LocalId>,
    /// The source of each `Shared<T>` alias's share — see
    /// `shared_alias_roots`. Read by [`Self::mark_release_order`].
    pub(in super::super) shared_roots: HashMap<LocalId, LocalId>,
    /// The releases of the batch being emitted that cannot be the one that
    /// frees their object, because a co-owner's release follows them in the
    /// same batch. Refilled by [`Self::mark_release_order`] as each exit is
    /// written, so the set describes that exit and never an earlier one.
    pub(in super::super) ruled_out: HashSet<LocalId>,
    /// The identity of each unwind cleanup list already interned for this
    /// function — keyed by the releases it is built from, so two sites with the
    /// same live owned locals take the same [`CleanupSetId`] and codegen emits
    /// one unwind arm for both.
    pub(in super::super) unwind_sets: HashMap<Vec<LocalId>, CleanupSetId>,
    pub(in super::super) errors: &'a mut Vec<SemanticError>,
    /// Span anchoring `cleanup_local_type_missing` diagnostics when the per-function local-type
    /// table loses a binding registered in the scope stack. Defends against a pre-pass drift;
    /// never fires in a sema-clean compilation.
    pub(in super::super) fn_span: Span,
    /// The function walked, which the journal lines about its names carry.
    pub(in super::super) function: FunctionId,
    /// Each binding's source name, for those lines alone: empty while no
    /// recorder is live.
    pub(in super::super) local_names: HashMap<LocalId, String>,
    /// Stores whose superseded buffer was handed to a name that still reaches it, or whose reclaim
    /// stands down. The reclaim before such a store is skipped: the buffer has a releaser, and the
    /// name that has it reads the buffer below the store.
    pub(in super::super) handed_on: HashSet<HirNodeId>,
    /// The release of the value a store into a local displaces, owed right
    /// after that store: the old value was copied into a temp before the store
    /// and the temp is what this releases. Filled by `reclaim_reassigned_local`
    /// and drained by whoever places the store — the statement walk, or the
    /// block tail that parks it in a block's result.
    pub(in super::super) store_epilogue: Vec<HirStmt>,
    /// The local the branches of the choice being bound state its owner in,
    /// from their marking until the flag is settled
    /// (`bindings::partly_owned_choice`).
    pub(in super::super) foreign_choice: Option<LocalId>,
    /// The block each local was declared in, by serial.
    ///
    /// Recorded for **every** binding, not only the owning ones: the name that
    /// inherits a release is typically one that owed nothing when it was
    /// declared (`let b = a` claims nothing — `a` holds the filing), and it is
    /// exactly that name a later `a = c` hands the abandoned backing to. A
    /// release is owed at the block of the name that emits it, so the block has
    /// to be known before anyone knows the name will emit anything.
    pub(in super::super) decl_scope: HashMap<LocalId, ScopeSerial>,
    /// The bindings that start at null and own what a store gives them: their
    /// release is filed at the declaration (`bindings::null_start`).
    pub(in super::super) null_starts: NullStarts,
    /// The locals whose value was released elsewhere — by a hand-written `drop`
    /// or by the callee an `own` argument went to — and no store has answered
    /// yet (`bindings::hand_release`): the evidence a later store of an owned
    /// value needs before it may give the name a release again.
    pub(in super::super) hand_released: HashMap<LocalId, HandRelease>,
    /// Every local some `drop` of the body names, read before the walk.
    pub(in super::super) dropped_by_hand: DroppedLocals,
    /// The locals that leave only as an argument of a call on a statement's
    /// spine (`MovedLocals::rebindable`): the ones a store after the move may
    /// give a release back to.
    pub(in super::super) rebindable_moves: HashSet<LocalId>,
    /// The locals handed to a callee on some paths only, and the flag each one
    /// carries once its declaration is walked (`bindings::drop_flags`). A local
    /// with a flag is answered there, never by `rebindable_moves`.
    pub(in super::super) drop_flags: DropFlags,
    /// Where each value of the untouched body goes (`bindings::departure_kinds`),
    /// read when a site states its departure.
    pub(in super::super) departures: BodyDepartures,
    /// The decision of each allocation site the walk has reached, filed where
    /// the site's binding is declared.
    pub(in super::super) decisions: SiteDecisions,
    /// What the copies of the deferred and `finally` bodies decided for their
    /// sites: the only decision of a site no fall-through reaches.
    pub(in super::super) decisions_of_copies: SiteDecisions,
    /// Whether the code being walked runs on an unwind edge.
    pub(super) unwinding: Unwinding,
    /// The fresh bindings the frame owns until they leave their block
    /// (`bindings::departing`), read at their declaration.
    pub(in super::super) departing: DepartingLocals,
    /// The candidates of each open block still in the frame's hands.
    pub(in super::super) departure_watch: DepartureWatch,
    /// Which local names storage another local owns — the relation a `let` or
    /// a pattern carries and a returned expression cannot show
    /// (`bindings::borrow_alias`). Read at every exit, so
    /// `let d = h.field(); return d;` keeps `h` alive exactly as
    /// `return h.field();` does.
    pub(in super::super) borrow_aliases: Reach<LocalId>,
    /// Projection-alias locals of an owned-array field (`let old = self.f`).
    /// Reassigning `self.f` displaces that buffer, so the alias is offered its
    /// release, owed at its own scope exit (`field_store`).
    pub(in super::super) field_aliases: HashMap<RootedField, FieldReaders>,
    /// Whether a field holds a value before a store, in this function.
    pub(in super::super) field_stores: FieldStoreRule,
    /// The fields this constructor releases when it raises after writing them.
    pub(in super::super) written_fields: WrittenFields,
    /// The scalar `Future<T>` locals a launch minted that this frame may owe a
    /// cancel: the handles **no** path reads, and the handles whose only reads
    /// are stores into a place ([`Self::handle_stores`]). A `let` of one
    /// registers a scope-exit `CancelFutureHandle`, so the task nothing joins
    /// releases the result it settles.
    ///
    /// A handle that any path awaits, returns or passes is absent, because the
    /// cancel is emitted once at an exit every reaching path shares and would
    /// otherwise release a row that path's owner still holds; such a handle
    /// leaks if another path abandons it, the direction that leaks rather than
    /// the one that frees twice. Computed by
    /// `handles::abandoned::abandoned_future_handles` before the walk
    /// rewrites the body.
    pub(in super::super) abandoned_futures: HashSet<LocalId>,
    /// How the body is compiled. A machine's locals become coroutine-frame
    /// fields after this pass, which rewrites the lists a raising site carries;
    /// a list built here for the scopes below a `try` floor would name storage
    /// that rewrite does not reach.
    pub(in super::super) machine: MachineForm,
    /// The launch handles whose only reads are stores into a place, and the
    /// stores the walk has cleared. Each store is followed by a statement
    /// clearing the local, so the exit cancel reaches only a handle still owned
    /// here.
    pub(in super::super) handle_stores: HandleStores,
    /// Every local the body assigns to after its declaration.
    ///
    /// A scope-exit destructor is registered against a **local**, but codegen
    /// runs it over the value that local holds when the scope ends.
    ///
    /// For a local nothing rebinds those are the same object; for a rebound one
    /// they are not, and the destructor runs over storage this declaration
    /// never allocated — possibly of another tier entirely.
    pub(in super::super) rebound_locals: HashSet<LocalId>,
    /// Which locals the body only indexes or measures and never re-binds — the
    /// one answer the escape stamp that places a buffer in its frame is also
    /// given.
    pub(super) index_only: IndexOnlyLocals,
    /// Container locals whose scope-exit destructor is **elided** (the escape
    /// passes promoted their whole owned graph off the heap). `walk::decl`
    /// files no `StackDtor` release for these.
    pub(super) dtor_elided_containers: HashSet<LocalId>,
    /// The fields stored into by naming their local, which a carried field's flag follows.
    pub(super) named_field_stores: NamedFieldStores,
    /// The object fields a `return` takes out of a holder it releases (`fields::taken_field`).
    pub(in super::super) taken_fields: TakenFields,
    /// The locals whose value may leave the body, which no snapshot may hold in
    /// their place; `None` when no loop can mix two storages (`reclaim::turns`).
    pub(in super::super) leaving_values: Option<LeavingValues>,
    /// The locals a loop may leave on another owner's storage: which storage they
    /// hold after it depends on the turns that ran, so none inherits a release.
    pub(in super::super) mixed_by_turns: HashSet<LocalId>,
    /// The locals whose release the caller keeps because the body hands them on
    /// — kept for the entry bindings of [`Self::enter_body`], which asks the
    /// reclaim scan the same question over the body once they exist.
    pub(in super::super) moved_out: HashSet<LocalId>,
    /// The `string` temps this function parked a producer in, whose value a
    /// struct literal may take over — see [`sole_use_temps`].
    pub(in super::super) sole_use_temps: sole_use_temps::SoleUseTemps<'a>,
    /// Mints hoisted return-value temps — checked, seeded past every existing
    /// local in [`Walker::for_function`] — and buffers them until the walk ends,
    /// when they are appended to the function's `locals`.
    pub(in super::super) minter: LocalMinter,
    /// **One backing, one release.** Every single-owner cleanup this pass
    /// emits is filed here against the storage it releases rather than against
    /// the binding that names it, so an alias — a re-bind, a reassignment, a
    /// field projection parked in a local — collapses onto the same backing and
    /// its second filing is refused instead of created (`release::file_release`).
    ///
    /// It also carries what this scope will **not** release: a moved-out, an
    /// explicitly freed, and a transition-consumed binding are withheld before
    /// the walk begins, so the claim a declaration files comes back
    /// `Claim::Withheld` with no skip test of its own.
    ///
    /// `HeapShared<T>` is deliberately absent — its discipline is
    /// exactly-*balanced*, not exactly-*once*; see the `release` module.
    pub(in super::super) releases: ReleaseLedger<Backed, ReleasePlan, Withheld>,
    /// Per-call-site owned-local cleanup snapshots (program-wide), keyed
    /// by the `Call` expression's `HirNodeId`. Written by
    /// [`Self::stamp_throwing_calls`]; stamped onto the raising nodes it
    /// names after the walk.
    pub(super) unwind_stamps: &'a mut HashMap<HirNodeId, UnwindCleanups>,
    /// What the raising sites evaluated ahead of a departure still answer for.
    pub(in super::super) still_owned: StillOwned,
    /// Reassigned owned locals whose superseded value is safe to reclaim before
    /// EVERY overwrite — the flow-insensitive floor
    /// (`reclaim::local_reclaim::eligible_reassigned_locals`). At a `s = V`
    /// store of such a local `walk::stmt` prepends `mk_dec_stmt(s)`, freeing
    /// the old value; scope-exit frees the final one — a disjoint set.
    ///
    /// A `string` is never in it: its superseded value is released *after* the
    /// store, which may read it — see [`Walker::string_accumulators`].
    pub(in super::super) reclaim_locals: HashSet<LocalId>,
    /// The reassigned `string` locals whose every store releases the value it
    /// superseded, and whose final value is released at scope exit
    /// (`reclaim::string_reclaim`).
    pub(in super::super) string_accumulators: StringAccumulators,
    /// Flow-sensitive EXTRA reclaim sites (assignment-expression ids): stores
    /// where a local aliased elsewhere is nonetheless uniquely owned
    /// (`reclaim::local_reclaim::flow_extra_sites`, solved with the kernel
    /// `solve_forward`). Reclaimed like a floor local, keyed per store.
    pub(in super::super) reclaim_flow_sites: HashSet<HirNodeId>,
    /// Reassigned owned locals whose launches the frame awaits on every normal
    /// exit and whose every store displaces a value only they hold
    /// (`reclaim::local_reclaim::eligible_after_tasks`). Such a store files the
    /// displaced value's release for the exits, behind the awaits.
    pub(in super::super) reclaim_after_tasks: HashSet<LocalId>,
    /// The locals whose launches the frame awaits on every normal exit
    /// (`HirLocal::launch_joins`): what one holds is released behind the awaits.
    pub(in super::super) joined_locals: HashSet<LocalId>,
    /// The `match` payload binders a stamped partial move gave the payload to
    /// ([`HirLocal::binder_owns_payload`](axle_hir::program::HirLocal::binder_owns_payload)):
    /// their union slot was cleared when the arm body started, so the binder is
    /// that arm's releaser.
    pub(in super::super) binder_owns_payload: HashSet<LocalId>,
    /// The binders the next block opened must release. Set immediately before
    /// an arm body's block and drained at that block's frame push, so a nested
    /// block never inherits an arm's bindings.
    pub(in super::super) pending_binders: Vec<LocalId>,
    /// Locals whose `T[]` slots hold objects nothing else can reach
    /// (`elements::elem_ownership::sole_object_owners`).
    ///
    /// This is the evidence `ArrayElementCleanup::classify` requires before it
    /// will name a `DtorThenFree` (or a `TraitObject` dispatch, through
    /// `classify_with`), and a binding absent from it gets a buffer
    /// free with its slots abandoned — a leak, never a second `free` on an
    /// object another owner still holds. The per-slot walk is the one release
    /// [`Self::releases`] cannot arbitrate: a slot's pointer is a runtime value.
    pub(in super::super) sole_object_owners: HashSet<LocalId>,
    /// The names whose objects those arrays release (`elements::placed_names`).
    pub(in super::super) placed_in_slots: HashSet<LocalId>,
    /// The arrays released, or left to the frame, with what their slots hold still
    /// in them (`ledger::release_audit` tells each once).
    pub(in super::super) slots_left: HashSet<LocalId>,
    /// The names that keep a closure environment to themselves, with its
    /// teardown (`program::closure_env`).
    pub(in super::super) sole_closure_names: HashMap<LocalId, ClosureEnvDrop>,
    /// The `own` array parameters every caller handed a sole owner and the body
    /// keeps alone (`elements::param_elements`): their entry bindings join
    /// [`Self::sole_object_owners`] when [`Self::enter_body`] mints them.
    pub(in super::super) sole_object_params: HashSet<ParamId>,
    /// The stores into a local that displace a value somebody holds a part of.
    pub(in super::super) read_past_stores: HashMap<HirNodeId, PartHolder>,
    /// The names something read out of which was given to an owner.
    pub(in super::super) given_out_of: HashSet<LocalId>,
    /// The subset of [`Self::sole_object_owners`] whose slots are only ever
    /// written, never read — the stricter evidence an element store needs,
    /// because the release it emits runs mid-scope (`elements::element_reclaim`).
    pub(in super::super) element_reclaim_locals: LocalElementOwners,
    /// Which awaited values this frame owns: those whose launch is proven to
    /// hand its result over, followed through the function's locals. A
    /// result awaited from a launch nothing proves may be an alias its real
    /// owner releases, and stays unreleased here.
    pub(in super::super) awaited: AwaitedValues<'a>,
}

impl NodeBuilder for Walker<'_> {
    fn node_ids(&mut self) -> &mut NodeIdAllocator {
        self.ids
    }
}
