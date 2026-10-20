//! The per-function cleanup walker: the state one body's rewrite carries.
//!
//! # Pipeline role
//!
//! `Walker` is the carrier every lowering step in this pass threads through —
//! the scope stack it pushes and pops, the program-level tables it reads, and
//! the [`axle_sema_kernel::ownership::ReleaseLedger`] that arbitrates who
//! releases what. The steps themselves live in sibling modules
//! (`handle_stmt`, `handle_decl`, `emit_dec`, `field_store`, `walker_ops`, …)
//! as inherent `impl Walker` blocks; what is here is the state plus the block
//! walk that owns the scope stack's balance. [`super::for_function`] builds one.
//!
//! # Entry / exit invariants
//!
//! Entry: every table borrowed here is already frozen for the walk — the facts
//! were computed under a shared borrow in [`super::driver`] before any body was
//! rewritten. Exit: the scope stack is empty again, every frame pushed by
//! `rewrite_block` having been popped by `finalize_block_tail`, and every
//! release this body owes has been filed against a backing exactly once.

use std::collections::{HashMap, HashSet};
use std::mem;

use axle_diagnostics::Span;
use axle_hir::visitor::{self, HirStmtRewrite};
use axle_hir::{
    CleanupSetId, FunctionId, HirBlock, HirFunction, HirNodeId, HirStmt, HirStmtKind, HirType,
    HirTypeDef, LocalId, NodeBuilder, NodeIdAllocator, ParamId, PointerNullability, TypeId,
    UnwindCleanups,
};
use axle_hir_facts::ownership::index_only::IndexOnlyLocals;
use axle_sema_kernel::ownership::{Closed, ReleaseLedger};

use super::borrow_alias;
use super::closure_env::ClosureEnvDrop;
use super::collectors::PlaceRoot;
use super::exit_retention::ExitRetention;
use super::field_plan::FieldPlan;
use super::field_store::FieldStoreRule;
use super::handle_store::HandleStores;
use super::net_zero_alias::NetZeroSources;
use super::release::{Backed, FieldReaders, ReleasePlan, Withheld};
use super::returns_fresh::ReturnedStorage;
use super::scope::{CleanupScope, ScopeSerial};
use super::sole_use_temps;
use super::string_reclaim::StringAccumulators;
use super::unwind_reach::{Raised, TryFrame};
use crate::error::SemanticError;
use crate::hir_analyses::memory::launch_result::AwaitedValues;
use crate::hir_passes::LocalMinter;

/// Whether the value of the block the walk is about to enter is read.
///
/// A block's tail is its value, and an assignment in tail position is typed by
/// its target, so a tail store may be lifted into a statement only where nobody
/// reads the block's value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum BlockPosition {
    /// A branch, a loop body, a `try` body: the tail's value is dropped.
    Statement,
    /// A block expression, or the body of a function that returns a value.
    Value,
}

impl BlockPosition {
    /// The position of `f`'s own body.
    pub(super) fn of_body(f: &HirFunction) -> Self {
        if f.body_yields_value() {
            Self::Value
        } else {
            Self::Statement
        }
    }
}

pub(super) struct Walker<'a> {
    pub(super) ids: &'a mut NodeIdAllocator,
    /// The receiver's parameter id, when this function has one — what makes
    /// `self` resolve to the same [`Backed::Param`] name as the parameter it
    /// is. `None` for a free function, where `SelfExpr` cannot appear.
    pub(super) self_param: Option<ParamId>,
    /// The entry bindings minted for the `own` parameters this scope is the sole
    /// owner of — see [`Self::enter_body`]. `register_owned_object_cleanup`
    /// reads it: an object reaching it through one of these carries a provenance
    /// the initialiser's *shape* cannot show, a bare parameter being neither an
    /// allocation nor a call.
    pub(super) adopted_params: HashSet<LocalId>,
    /// Stack of per-block bindings flagged for cleanup, in emission order.
    ///
    /// Each entry stores the local id alone: the release *shape* is resolved at
    /// emit time from `local_tys` and the plan the ledger holds, and whether the
    /// entry still owes anything at all is the ledger's answer too. Nothing is
    /// pushed here except through `register_cleanup*`, and nothing leaves except
    /// through `drop_scope_entry` — the doors that keep this order and the
    /// ledger saying the same thing about who releases what.
    pub(super) scopes: Vec<CleanupScope>,
    /// The serial the next pushed block takes. See [`CleanupScope::serial`].
    pub(super) next_scope_serial: ScopeSerial,
    /// The position of the block `rewrite_block` is about to enter — see
    /// [`BlockPosition`]. Read and reset at that entry, so a block nested in a
    /// statement position never inherits the value position of the one around it.
    pub(super) block_position: BlockPosition,
    /// `LocalId → type` lookup used by `emit_dec` to pick each binding's
    /// cleanup shape. A map (not a `Vec`) so the emit-time lookup is O(1)
    /// rather than a linear scan per dec (O(n²) over a function's decs).
    pub(super) local_tys: HashMap<LocalId, HirType>,
    /// `LocalId → nullability` stamped by `local_nullability`, so a scope-exit
    /// dec keeps the null guard its co-owning inc kept.
    pub(super) local_nullability: HashMap<LocalId, PointerNullability>,
    /// The bindings `refcount_balance` stamped `refcount_pair_is_net_zero`: an
    /// alias of an enclosing binding that nothing hands on, which owes no
    /// release because it took no share. Read off the stamp rather than
    /// recomputed — that pass runs before the `first_store` fold above, so the
    /// two see different bodies and a recomputation could take the dec without
    /// the inc.
    pub(super) net_zero_pairs: HashSet<LocalId>,
    /// What each of those aliases reads through, so an exit that reads one also
    /// reads the binding whose release would free it — see
    /// [`Self::reads_through`].
    pub(super) net_zero_sources: NetZeroSources,
    /// The source of each `Shared<T>` alias's share — see
    /// [`shared_alias_roots`]. Read by [`Self::mark_release_order`].
    pub(super) shared_roots: HashMap<LocalId, LocalId>,
    /// The releases of the batch being emitted that cannot be the one that
    /// frees their object, because a co-owner's release follows them in the
    /// same batch. Refilled per batch by [`Self::mark_release_order`], which
    /// [`Self::batch`] is the only caller of — so the set always describes the
    /// batch being emitted and never an earlier one.
    pub(super) ruled_out: HashSet<LocalId>,
    /// The identity of each unwind cleanup list already interned for this
    /// function — keyed by the releases it is built from, so two sites with the
    /// same live owned locals take the same [`CleanupSetId`] and codegen emits
    /// one unwind arm for both.
    pub(super) unwind_sets: HashMap<Vec<LocalId>, CleanupSetId>,
    pub(super) errors: &'a mut Vec<SemanticError>,
    /// Span anchoring `cleanup_local_type_missing` diagnostics when
    /// the per-function local-type table loses a binding registered
    /// in the scope stack. Defends against a pre-pass drift ; never
    /// fires in a sema-clean compilation.
    pub(super) fn_span: Span,
    /// Snapshot of `scopes.len()` taken at the entry of each
    /// enclosing loop body. `Break` / `Continue` flush every
    /// binding registered above the top of this stack so the
    /// allocation each loop iteration owned releases before the
    /// branch out of the loop.
    pub(super) loop_scope_depth: Vec<usize>,
    /// The enclosing `try` bodies, innermost last: where each one's scopes
    /// start, and which classes it receives. An exception a frame receives is
    /// handled in this frame, so it releases only the bindings registered
    /// above that frame's floor — the handler still reads everything below.
    /// One no frame receives leaves the function and releases all of them
    /// ([`super::unwind_reach`]).
    pub(super) try_frames: Vec<TryFrame>,
    /// Per-`FunctionId.0` declared `throws` classes — what a call to that
    /// function can raise. Read to ask the question above of a call site,
    /// where the `throw` statement reads its own stamp instead.
    pub(super) declared_throws: &'a [Raised],
    /// The program's type table — read for the `base` chain that says whether
    /// a `catch` clause receives a raised class ([`super::unwind_reach`]).
    pub(super) types: &'a [(TypeId, HirTypeDef)],
    /// Stores whose superseded buffer was handed to a name that still reaches
    /// it. The reclaim before such a store stands down: the buffer has a
    /// releaser, and the name that has it reads the buffer below the store.
    pub(super) handed_on: HashSet<HirNodeId>,
    /// The block each local was declared in, by serial.
    ///
    /// Recorded for **every** binding, not only the owning ones: the name that
    /// inherits a release is typically one that owed nothing when it was
    /// declared (`let b = a` claims nothing — `a` holds the filing), and it is
    /// exactly that name a later `a = c` hands the abandoned backing to. A
    /// release is owed at the block of the name that emits it, so the block has
    /// to be known before anyone knows the name will emit anything.
    pub(super) decl_scope: HashMap<LocalId, ScopeSerial>,
    /// Which local names storage another local owns — the relation a `let`
    /// carries and a returned expression cannot show. Read at every exit, so
    /// `let d = h.field(); return d;` keeps `h` alive exactly as
    /// `return h.field();` does.
    pub(super) borrow_aliases: borrow_alias::BorrowAliases,
    /// Projection-alias locals of an owned-array field (`let old = self.f`).
    /// Reassigning `self.f` displaces that buffer, so the alias is offered its
    /// release, owed at its own scope exit (`field_store`).
    pub(super) field_aliases: HashMap<(PlaceRoot, u32), FieldReaders>,
    /// The fields whose displaced values are proven safe to release before a
    /// store.
    pub(super) field_plan: &'a FieldPlan,
    /// Whether a field holds a value before a store, in this function.
    pub(super) field_stores: FieldStoreRule,
    /// Per handle-class `TypeId` → its native `close` teardown `FunctionId`.
    /// A `let` of a handle class in this map registers a scope-exit
    /// `CloseStdlibHandle`; one absent from it is left un-closed (a leak,
    /// never a double-free). The resolved id is copied onto the emitted
    /// statement so codegen needs no second lookup.
    pub(super) handle_teardowns: &'a HashMap<TypeId, FunctionId>,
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
    /// [`super::future_handle::abandoned_future_handles`] before the walk
    /// rewrites the body.
    pub(super) abandoned_futures: HashSet<LocalId>,
    /// Whether the body is an `async fn`'s. Its locals become coroutine-frame
    /// fields after this pass, which rewrites the lists a raising site carries;
    /// a list built here for the scopes below a `try` floor would name storage
    /// that rewrite does not reach.
    pub(super) in_async_body: bool,
    /// The launch handles whose only reads are stores into a place, and the
    /// stores the walk has cleared. Each store is followed by a statement
    /// clearing the local, so the exit cancel reaches only a handle still owned
    /// here.
    pub(super) handle_stores: HandleStores,
    /// Class `TypeId`s that own a user destructor. Read at array
    /// cleanup classification time to decide between
    /// `RefcountDec` (for `Shared<U>` elements) and
    /// `DtorThenFree(class)` (for `User<class>` elements with
    /// `~class()`).
    pub(super) destructors: &'a HashSet<TypeId>,
    /// Every local the body assigns to after its declaration.
    ///
    /// A scope-exit destructor is registered against a **local**, but codegen
    /// runs it over the value that local holds when the scope ends. For a local
    /// nothing rebinds those are the same object; for a rebound one they are
    /// not, and the destructor runs over storage this declaration never
    /// allocated — possibly of another tier entirely.
    pub(super) rebound_locals: HashSet<LocalId>,
    /// Which locals the body only indexes or measures and never re-binds — the
    /// one answer the escape stamp that places a buffer in its frame is also
    /// given.
    pub(super) index_only: IndexOnlyLocals,
    /// Container locals whose scope-exit destructor is **elided** (the escape
    /// passes promoted their whole owned graph off the heap). `handle_decl`
    /// files no `StackDtor` release for these.
    pub(super) dtor_elided_containers: HashSet<LocalId>,
    /// Enum `TypeId`s with at least one owning (`string`) payload field. A
    /// local of such an enum owes a scope-exit `DropEnumPayload`.
    pub(super) owning_enums: &'a HashSet<TypeId>,
    /// Every `TypeId` that names a struct. A struct local *is* its storage, so
    /// its `StackDtor` is handed the local's address; a class local already
    /// holds a pointer and its read is the operand.
    pub(super) struct_values: &'a HashSet<TypeId>,
    /// The struct types that carry a teardown — see
    /// [`super::program_tables::ProgramTables::value_destructors`].
    pub(super) value_destructors: HashSet<TypeId>,
    /// The locals whose release the caller keeps because the body hands them on
    /// — kept for the entry bindings of [`Self::enter_body`], which asks the
    /// reclaim scan the same question over the body once they exist.
    pub(super) moved_out: HashSet<LocalId>,
    /// The `string` temps this function parked a producer in, whose value a
    /// struct literal may take over — see [`sole_use_temps`].
    pub(super) sole_use_temps: sole_use_temps::SoleUseTemps,
    /// Mints hoisted return-value temps — checked, seeded past every existing
    /// local in [`Walker::for_function`] — and buffers them until the walk ends,
    /// when they are appended to the function's `locals`.
    pub(super) minter: LocalMinter,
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
    pub(super) releases: ReleaseLedger<Backed, ReleasePlan, Withheld>,
    /// `returns_owned_fresh[fid.0]` — what a call to that function leaves the
    /// caller holding. Gates the `Call`-init `DropOwnedObject` registration so a
    /// returned alias (`return this` builder chaining) is never double-freed.
    /// Only the *sole ownership* half is read here; the stronger `FreshAlloc`
    /// half is codegen's, and is what stamps `noalias`.
    pub(super) returns_owned_fresh: &'a [ReturnedStorage],
    /// `returns_owned_closure[fid.0]` — `Some(layout)` when that function
    /// returns a fresh heap-env closure on every path. Gates the `Call`-init
    /// `DropClosureEnv` registration for a `let g = make(...)` binding so the
    /// caller frees the environment once at scope exit, and carries the
    /// env-field layout so the teardown releases each co-owned `Shared<T>`.
    pub(super) returns_owned_closure: &'a [Option<ClosureEnvDrop>],
    /// The program's callee facts and what licenses pruning a call's operands
    /// from an exit. `facts` is the shared callee argument-ownership table
    /// (resolution + per-param ownership) the escape passes read too: it lets
    /// the `Return` handler tell a borrowed argument (which the callee cannot
    /// hand back) from one that may alias the returned value, and resolves a
    /// `Call`-init method receiver to its `FunctionId` so
    /// [`Self::call_returns_fresh_owned`] can consult `returns_owned_fresh`.
    pub(super) exit_retention: ExitRetention<'a>,
    /// `FunctionId.0` of every bodiless function — a shim, or a stdlib method
    /// compiled into `stdlib.bc`. Read with [`Self::opaque_returns`] by
    /// `acquisition_of` to tell a shim minting a handle from a method handing
    /// one back off its receiver.
    pub(super) native_fns: &'a HashSet<u32>,
    /// `FunctionId.0` of every stdlib method whose body returns a receiver
    /// field ([`axle_hir::HirProgram::stdlib_opaque_returns`]).
    pub(super) opaque_returns: &'a HashSet<u32>,
    /// Per-call-site owned-local cleanup snapshots (program-wide), keyed
    /// by the `Call` expression's `HirNodeId`. Written by
    /// [`Self::stamp_throwing_calls`]; stamped onto the raising nodes it
    /// names after the walk.
    pub(super) unwind_stamps: &'a mut HashMap<HirNodeId, UnwindCleanups>,
    /// Reassigned owned locals whose superseded value is safe to reclaim
    /// before EVERY overwrite — the flow-insensitive floor
    /// ([`super::local_reclaim::eligible_reassigned_locals`]). At a `s = V` store of
    /// such a local `handle_stmt` prepends `mk_dec_stmt(s)`, freeing the old
    /// value; scope-exit frees the final one — a disjoint set. A `string` is
    /// never in it: its superseded value is released *after* the store, which
    /// may read it — see [`Walker::string_accumulators`].
    pub(super) reclaim_locals: HashSet<LocalId>,
    /// The reassigned `string` locals whose every store releases the value it
    /// superseded, and whose final value is released at scope exit
    /// ([`super::string_reclaim`]).
    pub(super) string_accumulators: StringAccumulators,
    /// Flow-sensitive EXTRA reclaim sites (assignment-expression ids): stores
    /// where a local aliased elsewhere is nonetheless uniquely owned
    /// ([`super::local_reclaim::flow_extra_sites`], solved with the kernel
    /// `forward_dataflow`). Reclaimed like a floor local, keyed per store.
    pub(super) reclaim_flow_sites: HashSet<HirNodeId>,
    /// Locals whose `T[]` slots hold objects nothing else can reach
    /// ([`super::elem_ownership::sole_object_owners`]).
    ///
    /// This is the evidence `ArrayElementCleanup::classify` requires before it
    /// will name a `DtorThenFree`, and a binding absent from it gets a buffer
    /// free with its slots abandoned — a leak, never a second `free` on an
    /// object another owner still holds. The per-slot walk is the one release
    /// path [`Self::releases`] cannot arbitrate: a slot's pointer is a runtime
    /// value, so no claim can be filed against it and the arity has to be
    /// proven about the buffer instead.
    pub(super) sole_object_owners: HashSet<LocalId>,
    /// Which awaited values this frame owns: those whose launch is proven to
    /// hand its result over, followed through the function's locals. A
    /// result awaited from a launch nothing proves may be an alias its real
    /// owner releases, and stays unreleased here.
    pub(super) awaited: AwaitedValues<'a>,
}

impl<'a> Walker<'a> {
    /// The ledger's closing answer, in the names this pass files — see
    /// [`ReleaseLedger::close`].
    ///
    /// The ledger is taken rather than borrowed: the answer is the walk's last
    /// word, so the report and the ledger it came from cannot come to disagree
    /// afterwards.
    pub(super) fn close_releases(&mut self) -> Closed<Backed> {
        mem::replace(&mut self.releases, ReleaseLedger::new()).close()
    }

    /// Run `reach` with every block it enters read as a value position — the
    /// blocks [`visitor::rewrite_value_blocks`] diverts to `rewrite_block`.
    pub(super) fn reaching_value_blocks(&mut self, reach: impl FnOnce(&mut Self)) {
        let outer = mem::replace(&mut self.block_position, BlockPosition::Value);
        reach(self);
        self.block_position = outer;
    }

    /// Lift a store parked in `block`'s tail into its statements, when the
    /// statement walk owes something around it: the release of the value it
    /// supersedes, or the clearing of the handle it gives away. Left in the tail
    /// those stores would reach neither.
    fn settle_tail_stores(&self, block: &mut HirBlock) {
        block.settle_result_as_statement(|store| {
            self.string_accumulators.store_target(store).is_some()
                || self.superseding_shared_store(store).is_some()
                || self.handle_stores.surrounds(store)
        });
    }
}

impl NodeBuilder for Walker<'_> {
    fn node_ids(&mut self) -> &mut NodeIdAllocator {
        self.ids
    }
}

impl HirStmtRewrite for Walker<'_> {
    /// Scope-managing block walk: push a cleanup frame, rewrite each
    /// statement, then append fall-through decs (LIFO) for every
    /// binding the frame owns — unless the block ends on a terminator
    /// (a trailing dec after `return` / `throw` / `break` / `continue`
    /// would be unreachable IR).
    fn rewrite_block(&mut self, block: &mut HirBlock) {
        let position = mem::replace(&mut self.block_position, BlockPosition::Statement);
        if position == BlockPosition::Statement {
            self.settle_tail_stores(block);
        }
        self.scopes.push(CleanupScope {
            serial: self.next_scope_serial,
            entries: Vec::new(),
        });
        self.next_scope_serial = self.next_scope_serial.next();

        let mut rewritten: Vec<HirStmt> = Vec::with_capacity(block.stmts.len() + 2);
        let stmts = mem::take(&mut block.stmts);
        for mut stmt in stmts {
            // Reach the value-position blocks (a `match` arm body, a block
            // expression) that `walk_stmt_rewrite` skips, so their owning
            // bindings get scope-exit cleanup. Each is rewritten through its own
            // pushed scope frame, so the enclosing stack is undisturbed.
            self.reach_blocks_of(&mut stmt);
            self.rewrite_stmt(stmt, &mut rewritten);
        }
        // The tail result may itself host a value-position block
        // (`fn f() { … match k { … } }`); clean those arm bodies too. The
        // enclosing-binding hoist for the result is handled by
        // `finalize_block_tail`. In statement position the result is dropped,
        // so a trailing `match` keeps its arms in statement position too.
        if let Some(result) = block.result.as_mut() {
            match position {
                BlockPosition::Statement => self.reach_discarded_expr(result),
                BlockPosition::Value => {
                    self.reaching_value_blocks(|walker| {
                        visitor::rewrite_value_blocks(walker, result);
                    });
                }
            }
        }

        // A tail-position store parks its value in `result`, where `handle_stmt`
        // never sees it (`if (cond) { a = c; }`), so the ledger move and the
        // reclaim are owed here too. The order is load-bearing: a reclaim
        // without the move double-releases a buffer the name no longer holds.
        if let Some(result) = block.result.as_ref() {
            if let Some(serial) = self.scopes.last().map(|s| s.serial) {
                self.defuse_tail_realiased_assigns(result, serial);
            }
            self.reclaim_reassigned_local(result, result.span, &mut rewritten);
            self.handle_field_store(result, &mut rewritten);
        }

        self.finalize_block_tail(block, &mut rewritten);
        block.stmts = rewritten;
        self.block_position = position;
    }

    fn rewrite_stmt(&mut self, stmt: HirStmt, out: &mut Vec<HirStmt>) {
        if let HirStmtKind::Expression(expr) = &stmt.kind {
            if let Some(local) = self.superseding_shared_store(expr) {
                self.release_superseded_shared(local, stmt, out);
                return;
            }
        }
        self.handle_accumulator_stmt(stmt, out);
    }
}
