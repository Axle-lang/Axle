//! Insert end-of-scope cleanup for every local binding that owns a heap
//! allocation. The emitted shape is chosen in [`emit_dec`] from the
//! binding's type and originating allocation:
//!
//! * `HeapShared<T>` → `HirExprKind::RefcountDec`, which pairs with the
//!   codegen-side decrement-and-drop in
//!   `axle_codegen::hir_codegen::alloc::refcount`: when the strong count
//!   reaches zero the codegen block invokes the destructor (if any) then
//!   calls `axle_shared_free`. A `Nullable<HeapShared<T>>` (a
//!   `Weak::upgrade` recovery) rides the same null-safe dec.
//! * `HeapWeak<T>` → `HirExprKind::WeakDec` — release one weak reference.
//! * A dynamic `T[]` (`Array { size: Dynamic, .. }`) →
//!   `HirStmtKind::FreeArray`, with a per-element cleanup discriminator
//!   (so a `Shared<U>[]` releases each refcount and a `User<U>[]` runs
//!   `~U()` per slot before the buffer is freed).
//! * A headerless heap array *buffer* local (`T[N](v)`, typed
//!   `HeapOwned<T>` by `promote_array_size`) → `HirStmtKind::DropArray`,
//!   freed tier-correctly: `libc::free` for the libc tier,
//!   `__axle_runtime_huge_free(base, size)` (munmap) for the mmap tier,
//!   at `ptr` (no header) or `ptr - ARRAY_HEADER_SIZE` (`malloc<T>`).
//! * A single `HeapOwned<T>` object (or the `Nullable<HeapOwned<T>>` a
//!   `Shared::try_unwrap` recovers) → `HirStmtKind::DropOwnedObject`:
//!   optional `__dtor` then `libc::free` at the raw pointer.
//! * A stack-promoted class with a `drop()` → `HirStmtKind::StackDtor`
//!   (no allocation to free — only the dtor runs before the frame pops).
//!
//! Insertion points (uniform for every shape):
//!
//! - **Fall-through** at the end of the block that declared the
//!   binding (skipped when the block already ends on a terminator).
//! - **Before `Return`** for every owning binding still in scope.
//!   A binding the returned value truly escapes through — the
//!   binding itself, or an owning projection — is skipped: the read
//!   must outlive the cleanup, or the caller would receive freed
//!   memory. When the returned value is a self-contained scalar
//!   (`is_returnable_pod`) merely *derived* from an owning binding
//!   (`return c.n;`, `return arr[0];`), the value is hoisted into a
//!   temp materialised before the frees, then every owning binding is
//!   released, then the temp is returned — the scalar can't alias
//!   freed storage, so the binding is freed instead of leaked.
//! - **Before `Throw`** — the thrown value is an exception object, so
//!   the escape-skip path applies (never the POD hoist).
//!
//! Bindings inherited from the function's parameters are not
//! cleaned up: the caller passed in an existing reference and
//! keeps ownership.
//!
//! ## One backing, one release
//!
//! This is a conservative cleanup, not a full alias analysis, and its whole
//! anti-double-free discipline is one sentence: a release is filed against the
//! **storage**, not against the binding that names it. [`release`] states the
//! vocabulary — which names exist, what a release looks like — and
//! [`axle_sema_kernel::ownership::ReleaseLedger`] holds the arity: aliases
//! collapse onto one backing, and a second filing is **refused** rather than
//! created.
//!
//! Six single-owner shapes ride it — a dynamic `T[]`, a headerless heap array
//! buffer, an owning (`string`-payload) enum value, a `Weak<T>` slot, a stdlib
//! handle's registry index, a stack object's destructor. They used to keep a
//! set each plus a pairwise test each, restated in prose beside every branch;
//! a seventh would have been one consultation short of correct, and nothing
//! would have gone red. `Weak<T>` is here rather than with the refcounted
//! bindings because its `WeakDec` has no `WeakInc` counterpart in the HIR, so
//! `refcount_balance` cannot raise the weak count at an alias the way it does
//! for a strong `Shared`.
//!
//! `HeapShared<T>` / `Nullable<HeapShared<T>>` are deliberately **off** the
//! ledger: each alias is a distinct strong-refcount slot, balanced one-for-one
//! by `refcount_balance`'s `RefcountInc`, so every alias keeps its own
//! scope-exit dec. Their discipline is exactly-*balanced*, not
//! exactly-*once*. That is also why a withholding carries a **reason**: a
//! `Shared` passed to a callee is borrowed and keeps its dec, while one
//! consumed by an `own ↔ Shared` transition loses it.
//!
//! ## Submodules
//!
//! - [`release`] — [`release::Backed`] (the names that reach storage),
//!   [`release::ReleasePlan`] (what a release is), [`release::Withheld`] (why
//!   one is not owed) and `file_release`, the one door a registration goes
//!   through.
//! - [`handle_stmt`] — the per-`HirStmtKind` dispatcher.
//! - [`handle_decl`] — the per-binding ownership reasoning a
//!   `VariableDecl` contributes (which cleanup shape), routed to from
//!   `handle_stmt`.
//! - [`emit_dec`] — picks `StackDtor` / `FreeArray` / `DropArray` /
//!   `DropOwnedObject` / `WeakDec` / `RefcountDec` for a single owning
//!   binding at scope exit.
//! - [`collectors`] — the pre-walk `HirVisit` passes that fill the
//!   withholdings (`collect_locals`, `collect_transition_consumed`,
//!   `collect_moved_out`, `collect_explicit_freed`).
//! - [`walker_ops`] — the shared cleanup mechanics (loop/exit dec
//!   emission, the return-value temp minter, the classification hooks).

mod acquisition;
mod block_tail;
mod classify;
mod collectors;
mod elem_ownership;
mod emit_dec;
mod explicit_free;
mod handle_decl;
mod handle_return;
mod handle_stmt;
mod local_cfg;
mod local_flow;
mod local_reclaim;
mod own_params;
mod realias;
mod release;
pub(in crate::hir_passes) mod returns_fresh;
mod sole_use_temps;
mod terminates;
#[cfg(test)]
mod test_support;
mod walker_ops;

/// Re-exported for `hir_passes::async_lowering`: the exact node-id
/// predicate `stamp_throwing_calls` uses to key `call_site_unwind_cleanups`,
/// needed there to scope a later rewrite of that side table to one
/// function's own entries (see `walker_ops::collect_throwing_site_ids`).
pub(crate) use walker_ops::collect_throwing_site_ids;

use std::collections::{HashMap, HashSet};

use collectors::{
    collect_explicit_freed, collect_locals, collect_moved_out, collect_owning_enums,
    collect_transition_consumed, PlaceRoot, TeardownFacts,
};

use crate::hir_analyses::alloc_routing::classify_array_buffer_init;
use release::{Backed, FieldReaders, ReleasePlan, Withheld};
use returns_fresh::ReturnedStorage;

use crate::error::SemanticError;
use crate::hir_passes::LocalMinter;
use axle_diagnostics::Span;
use axle_hir_facts::ownership::retention::OwnershipFacts;
use axle_sema_kernel::ownership::ReleaseLedger;

use axle_hir::visitor::{HirStmtRewrite, HirVisit};
use axle_hir::NodeBuilder;
use axle_hir::{
    FunctionId, HirBlock, HirExpr, HirExprKind, HirFunction, HirFunctionKind, HirNodeId,
    HirProgram, HirStmt, HirStmtKind, HirType, LocalId, NodeIdAllocator, TypeId, TypeIndices,
};

/// The environment-teardown layout a caller's `DropClosureEnv` needs: the
/// full env-struct field types (so codegen builds the struct type to GEP)
/// and the co-owned `Shared<T>` fields to `RefcountDec` before freeing the
/// buffer. A scalar-only environment carries both empty — the free needs
/// no layout.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct ClosureEnvDrop {
    pub(super) field_tys: Vec<HirType>,
    pub(super) owned_fields: Vec<axle_hir::OwnedEnvField>,
}

/// Per-function `returns_owned_closure[fid.0]`: `Some(drop)` when the
/// function provably hands its caller a freshly-allocated **heap-environment**
/// closure on a return / tail path. A caller binding the result
/// (`let g = make(...)`) is then the sole owner of that environment and
/// frees it once at scope exit via [`HirStmtKind::DropClosureEnv`], releasing
/// each co-owned `Shared<T>` field named in `drop` first.
///
/// Detected structurally: a `Closure` node with `env_tier == Heap`
/// appearing directly as a `Return` value or the body's tail result
/// (peeling nothing — a returned alias / local is deliberately excluded,
/// mirroring `returns_fresh` for owned objects, so this never double-frees
/// a value another owner already frees). `env_tier` and each capture's
/// `refcount_on_capture` are stamped by escape analysis, which runs before
/// drop-insertion.
///
/// When a function returns heap-env closures on several paths, the caller's
/// single `DropClosureEnv` cannot tell which env-field layout is live at
/// runtime. A scalar-only free needs no layout, so divergent scalar shapes
/// stay `Some` (empty layout). But divergent shapes that carry co-owned
/// `Shared<T>` fields cannot be released soundly from one site, so the
/// function is conservatively left `None` — the caller registers no
/// teardown and the environment leaks (memory-safe), never double-frees.
fn compute_returns_owned_closure(program: &HirProgram) -> Vec<Option<ClosureEnvDrop>> {
    program
        .functions
        .iter()
        .map(|f| {
            let mut w = ClosureReturnWalk {
                returned: Vec::new(),
            };
            w.visit_block(&f.body);
            reconcile_returned_closures(w.returned)
        })
        .collect()
}

/// Collapse the heap-env closures a function returns into one teardown
/// layout, or `None` when none escape / the owning shapes diverge.
fn reconcile_returned_closures(returned: Vec<ClosureEnvDrop>) -> Option<ClosureEnvDrop> {
    let mut iter = returned.into_iter();
    let first = iter.next()?;
    let any_owned = |d: &ClosureEnvDrop| !d.owned_fields.is_empty();
    // A scalar-only free needs no layout, so an environment with no co-owned
    // field is released the same way regardless of its field types.
    if !any_owned(&first) && iter.clone().all(|d| !any_owned(&d)) {
        return Some(ClosureEnvDrop::default());
    }
    // At least one path co-owns a `Shared<T>`: every returned closure must
    // agree on the exact teardown, or the single caller site cannot release
    // the right fields soundly.
    if iter.all(|d| d == first) {
        Some(first)
    } else {
        None
    }
}

struct ClosureReturnWalk {
    returned: Vec<ClosureEnvDrop>,
}

impl axle_hir::visitor::HirVisit for ClosureReturnWalk {
    fn visit_block(&mut self, block: &HirBlock) {
        if let Some(tail) = &block.result {
            self.note(tail);
        }
        axle_hir::visitor::walk_hir_block(self, block);
    }

    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::Return(Some(e)) = &stmt.kind {
            self.note(e);
        }
        axle_hir::visitor::walk_hir_stmt(self, stmt);
    }
}

impl ClosureReturnWalk {
    fn note(&mut self, e: &HirExpr) {
        if let HirExprKind::Closure(c) = &e.kind {
            if matches!(c.env_tier, axle_hir::EnvTier::Heap) {
                self.returned.push(closure_env_drop(c));
            }
        }
    }
}

/// Build the teardown layout of one heap-env closure: its ordered field
/// types plus the co-owned `Shared<T>` fields (`refcount_on_capture`) that
/// the env teardown must `RefcountDec`. The owning decision is read off
/// each capture's stamped flag — never re-derived from the field type here.
pub(super) fn closure_env_drop(c: &axle_hir::HirClosure) -> ClosureEnvDrop {
    let field_tys = c.captures.iter().map(|cap| cap.ty.clone()).collect();
    let owned_fields = c
        .captures
        .iter()
        .enumerate()
        .filter(|(_, cap)| cap.refcount_on_capture)
        .map(|(i, cap)| axle_hir::OwnedEnvField {
            index: i as u32,
            class_id: cap.ty.peel_class_id(),
        })
        .collect();
    ClosureEnvDrop {
        field_tys,
        owned_fields,
    }
}

/// `true` for a single heap object that scope-exit cleanup must
/// `dtor`-then-`free`: a `HeapOwned<T>` (e.g. `new T()`) or a
/// `Nullable<HeapOwned<T>>` (the value `Shared::try_unwrap` recovers).
/// Unlike `T[]` it carries no `[capacity|length]` header, so it is freed
/// at the raw pointer. `HeapShared` (refcounted) and arrays are handled
/// by their own paths.
fn is_drop_owned_object(ty: &HirType) -> bool {
    drop_owned_object_nullable(ty).is_some()
}

/// The `nullable` teardown flag for a drop-owned heap object, or `None`
/// when `ty` is not one. `Some(false)` for a plain `HeapOwned<T>`;
/// `Some(true)` for a `Nullable<HeapOwned<T>>` (the value
/// `Shared::try_unwrap` recovers, whose free is guarded by a null
/// check). One classification consumed by both the registration side
/// ([`is_drop_owned_object`]) and the emission side (`emit_dec`), so the
/// two phases cannot disagree on what counts as a drop-owned object.
fn drop_owned_object_nullable(ty: &HirType) -> Option<bool> {
    match ty {
        HirType::HeapOwned(_) => Some(false),
        HirType::Nullable(inner) if matches!(inner.as_ref(), HirType::HeapOwned(_)) => Some(true),
        _ => None,
    }
}

pub fn run(program: &mut HirProgram, errors: &mut Vec<SemanticError>) {
    // `escape_analyse` is `PassTier::Lower` and every boundary refuses a request
    // to leave a mandatory pass out, so a false bit is a schedule that ran wrong,
    // not a configuration. Nothing to accommodate it with either: with no stamp,
    // reading a surviving `HeapAlloc` as escaped leaks thirteen samples and
    // reading it as still owned double-frees eleven. The walk below falls back to
    // the leak side, the safer of the two wrongs, behind this error.
    if !program.analyses_run.escape_analysis {
        errors.push(SemanticError::pass_schedule_invalid(
            "drop_insertion: the escape analysis did not run, so no allocation carries a verdict to read",
            Span::new(0, 0),
        ));
    }
    let mut ids = program.take_node_id_allocator();
    // Snapshot the destructor registry once so the per-function
    // walker can decide between `RefcountDec` / `DtorThenFree` for
    // array-element cleanups without a re-walk.
    let destructors: HashSet<TypeId> = TypeIndices::compute(program)
        .destructors
        .keys()
        .copied()
        .collect();
    // Program-level lookups for the move/borrow-aware `moved_out`
    // collector and the `Call`-init owned-object teardown: which callee
    // params are `own` (a true move) vs borrowed, and which functions
    // provably return a fresh owned object. Computed once under a shared
    // borrow, before the mutable per-function rewrite loop.
    let facts = OwnershipFacts::build(program);
    let returns_owned_fresh = returns_fresh::compute(program, &facts);
    // The bodiless functions of this compilation and the stdlib methods whose
    // body hands back a receiver field — what `acquisition_of` reads to tell a
    // shim minting a handle from a getter handing one back.
    let native_fns: HashSet<u32> = program
        .functions
        .iter()
        .filter(|f| f.is_native)
        .map(|f| f.id.0)
        .collect();
    let opaque_returns: HashSet<u32> = program.stdlib_opaque_returns.iter().map(|f| f.0).collect();
    // Which functions hand back a fresh heap-env closure (`make(): (i32)=>i32
    // { return (x)=>x+n; }`) — a caller binding the result owns the env.
    let returns_owned_closure = compute_returns_owned_closure(program);
    // Persist the per-function freshness verdict on the HIR so codegen can
    // stamp return-position `noalias` (a freshly-minted owned allocation
    // aliases nothing the caller already holds). Same SSOT the `Call`-init
    // teardown below consumes — one proof, two readers. Stamped for every
    // function (positional with `compute`'s output) before the rewrite loop
    // skips destructors / carried bodies.
    for (f, &storage) in program.functions.iter_mut().zip(returns_owned_fresh.iter()) {
        // A proven `true` carries the rule it was proved under — every return
        // path yields an allocation made on that path — so a transformation
        // that re-routes the returns drops the claim instead of inheriting it.
        // A `false` is the conservative default, which no rule established.
        // Stamped for an owned-object return only: that is the slot codegen
        // marks `noalias`, and the verdict now also covers buffers and values
        // whose return slot it does not describe.
        let object_return = matches!(f.return_type, HirType::HeapOwned(_));
        f.returns_fresh_alloc = if object_return && storage.is_fresh_alloc() {
            axle_hir::Stamped::new(
                true,
                axle_hir::PassId::DropInsertion,
                axle_hir::Reason::EveryReturnPathFreshAlloc,
            )
        } else {
            axle_hir::Stamped::conservative(false)
        };
    }
    // Enums with a resource-owning payload field (`string` or an owning
    // object `HeapOwned<User>`): a local of one needs a tag-keyed
    // `DropEnumPayload` at scope exit to free the active variant's owned
    // fields. A payload-free / scalar-only enum has nothing to drop.
    let owning_enums = collect_owning_enums(program);
    // Every `TypeId` that names a **struct**. A struct local's teardown takes
    // the local's *address*: the value is the storage, where a class local
    // holds a pointer to it, and a destructor's `self` always crosses as a
    // pointer.
    let struct_values: HashSet<TypeId> = program
        .types
        .iter()
        .filter(|(_, def)| matches!(def, axle_hir::HirTypeDef::Struct { .. }))
        .map(|(tid, _)| *tid)
        .collect();
    // The `close` teardown FunctionId of every handle class — read here
    // (a disjoint field from the `&mut program.functions` loop below) so a
    // handle local's scope-exit `CloseStdlibHandle` carries the resolved id.
    let handle_teardowns = &program.stdlib_handle_teardowns;
    let tables = ProgramTables {
        destructors: &destructors,
        owning_enums: &owning_enums,
        struct_values: &struct_values,
        facts: &facts,
        returns_owned_fresh: &returns_owned_fresh,
        native_fns: &native_fns,
        opaque_returns: &opaque_returns,
        returns_owned_closure: &returns_owned_closure,
        handle_teardowns,
    };
    // Per-call-site owned-local cleanup snapshots, collected across the
    // function loop and handed to the program once the (mutable) loop
    // borrow ends. See `HirProgram::call_site_unwind_cleanups`.
    let mut unwind_stamps: HashMap<HirNodeId, Vec<HirStmt>> = HashMap::new();
    for f in &mut program.functions {
        // A destructor must not decrement `self` — it would re-enter
        // the free path. Codegen invokes dtors with the receiver as
        // a borrow.
        if matches!(f.kind, HirFunctionKind::Destructor { .. }) {
            continue;
        }
        // A body reconstructed from a precompiled generic stdlib class
        // already carries its drop statements (inserted at stdlib build
        // time, type-substituted per instance) — re-inserting them here
        // would double-free.
        if f.carried_body {
            continue;
        }
        rewrite_function(f, &mut ids, errors, tables, &mut unwind_stamps);
    }
    program.restore_node_id_allocator(ids);
    // The same snapshots on the nodes they were keyed by.
    stamp_node_unwind_cleanups(program, &unwind_stamps);
    program.call_site_unwind_cleanups = unwind_stamps;
}

/// Copy each unwind-cleanup snapshot onto the raising node it was keyed by.
///
/// The table is keyed by every throwing *site* — a call, a constructor
/// allocation, an `Await` / `AwaitTimeout` ([`walker_ops::collect_throwing_site_ids`])
/// — and each of those node shapes carries the list itself
/// ([`axle_hir_facts::cfg::unwind`]), so a reader consulting the node alone
/// sees exactly what the table holds for it. A node the walk never reaches keeps
/// the unstamped state, which replays nothing: a leak on the throwing path, never
/// a second release of a binding the normal path already dropped.
fn stamp_node_unwind_cleanups(program: &mut HirProgram, stamps: &HashMap<HirNodeId, Vec<HirStmt>>) {
    if stamps.is_empty() {
        return;
    }
    let mut w = UnwindStamper { stamps };
    for f in &mut program.functions {
        axle_hir::visitor::walk_hir_block_mut(&mut w, &mut f.body);
    }
}

struct UnwindStamper<'a> {
    stamps: &'a HashMap<HirNodeId, Vec<HirStmt>>,
}

impl axle_hir::visitor::HirVisitMut for UnwindStamper<'_> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        if let Some(stmts) = self.stamps.get(&expr.id) {
            axle_hir_facts::cfg::unwind::set_node_unwind_cleanups(expr, stmts);
        }
        axle_hir::visitor::walk_hir_expr_mut(self, expr);
    }
}

/// The read-only, program-level lookup tables every per-function rewrite
/// shares: the destructor registry, per-callee parameter ownership +
/// method-dispatch table (move/borrow-aware `moved_out`), and the
/// `returns_owned_fresh` set (`Call`-init owned-object teardown).
#[derive(Clone, Copy)]
struct ProgramTables<'a> {
    destructors: &'a HashSet<TypeId>,
    owning_enums: &'a HashSet<TypeId>,
    /// Every `TypeId` that names a struct — see [`Walker::struct_values`].
    struct_values: &'a HashSet<TypeId>,
    facts: &'a OwnershipFacts,
    returns_owned_fresh: &'a [ReturnedStorage],
    /// `returns_owned_closure[fid.0]` — see [`compute_returns_owned_closure`].
    returns_owned_closure: &'a [Option<ClosureEnvDrop>],
    /// `FunctionId.0` of every function with no body in this compilation.
    native_fns: &'a HashSet<u32>,
    /// `FunctionId.0` of every stdlib method whose body hands back a receiver
    /// field ([`HirProgram::stdlib_opaque_returns`]).
    opaque_returns: &'a HashSet<u32>,
    /// `(function, local)` of every inlined stack container whose owned graph
    /// was fully promoted off the heap (`hir_passes::escape::owned_stack`);
    /// its destructor is elided.
    /// Per handle-class `TypeId` → its native `close` teardown `FunctionId`
    /// ([`HirProgram::stdlib_handle_teardowns`]). Gates the scope-exit
    /// `CloseStdlibHandle` a handle local receives.
    handle_teardowns: &'a HashMap<TypeId, FunctionId>,
}

/// The locals whose release this body performs somewhere other than a scope
/// exit, each with the reason — a `free` written by hand, a move into a
/// callee, an `own ↔ Shared` transition.
///
/// Read off the source, and handed straight to the ledger: it is the ledger
/// that keeps both indexes of the fact (the storage it closes, and the name it
/// was written against), so nothing here holds a second copy that could
/// disagree with it.
fn withheld_by_name(f: &HirFunction, moved_out: &HashSet<LocalId>) -> Vec<(LocalId, Withheld)> {
    let by_hand = collect_explicit_freed(&f.body).into_iter();
    moved_out
        .iter()
        .copied()
        .map(|l| (l, Withheld::MovedOut))
        .chain(by_hand.map(|l| (l, Withheld::ReleasedByHand)))
        .chain(
            collect_transition_consumed(&f.body)
                .into_iter()
                .map(|l| (l, Withheld::TransitionConsumed)),
        )
        .collect()
}

/// The ledger a function starts its walk with: empty of claims, and already
/// carrying every backing this scope will **not** release.
///
/// The three facts are collected by pre-walks, before any claim exists, and
/// withholding is order-independent — a claim filed later on a withheld
/// backing comes back [`axle_sema_kernel::ownership::Claim::Withheld`], so the
/// walk needs no skip test of its own:
///
/// * **moved out** — passed as an `own` argument, stored into an outliving
///   place, spawned. The new holder releases it;
/// * **explicitly released** — `free(local)`, or a handle the author
///   `free(local)`. A `close()` is not one of them: it releases the
///   resource, never the registration, which the compiler owns and stamps;
/// * **consumed by a transition** — `Shared::wrap(x)` / `Shared::try_unwrap(s)`
///   reclaim the operand's storage in their own lowering;
/// * **held by the caller** — every parameter whose convention is not `own`.
///   `Borrowed` and `Mutable` both read "caller retains ownership", so storage
///   reached through one is released at the call site and must not be released
///   here as well. An `own` parameter is deliberately left undeclared: this
///   scope *is* its owner, so a binding that reaches it claims the release and
///   is granted it.
fn withheld_ledger(
    f: &HirFunction,
    released: &[(LocalId, Withheld)],
) -> ReleaseLedger<Backed, ReleasePlan, Withheld> {
    let mut ledger = ReleaseLedger::new();
    // Every displacement is discarded deliberately here and below: this runs
    // *before* the walk, so no name is on the emission stack yet and there is
    // nothing a revoked filing could strand. During the walk the answer is the
    // opposite one — see `release::Walker::honour`.
    for (local, reason) in released.iter().copied() {
        let _ = ledger.withhold(Backed::Local(local), reason);
    }
    // The caller's names, filed before any claim so the order the two facts are
    // discovered in does not matter — a `let b = xs` reached later collapses
    // onto a backing that is already spoken for.
    for p in f.params.iter().filter(|p| !p.ownership.retains_argument()) {
        let _ = ledger.withhold(Backed::Param(p.id), Withheld::CallerOwned);
    }
    ledger
}

fn rewrite_function(
    f: &mut HirFunction,
    ids: &mut NodeIdAllocator,
    errors: &mut Vec<SemanticError>,
    tables: ProgramTables,
    unwind_stamps: &mut HashMap<HirNodeId, Vec<HirStmt>>,
) {
    let local_tys: HashMap<LocalId, HirType> =
        f.locals.iter().map(|l| (l.id, l.ty.clone())).collect();
    // Container locals whose destructor the escape passes elided (their owned
    // graph is fully off the heap) — read off each binding's own stamp, so the
    // fact travels with the node rather than being looked up by id in a table
    // a later re-materialisation would leave behind.
    let dtor_elided_containers: HashSet<LocalId> = f
        .locals
        .iter()
        .filter(|l| l.frame_reclaims_owned_graph)
        .map(|l| l.id)
        .collect();
    // The move set is computed first because both reclaim gates read it: a
    // local already given away (an `own` argument, a store into an
    // outliving place, a `spawn` operand) must not have its superseded
    // value reclaimed — the new holder is still reading it.
    // Computed here rather than at the Walker literal below: the move set
    // reads the same fact, so both see one answer.
    let rebound_locals = axle_hir_facts::place::writes::written_locals(&f.body);
    let moved_out = collect_moved_out(
        &f.body,
        tables.facts,
        TeardownFacts {
            destructors: tables.destructors,
            rebound_locals: &rebound_locals,
        },
    );
    // A struct whose type carries a teardown is reclaimable too: the local is
    // the storage, so a re-assignment overwrites its fields and what they held
    // loses its last name at that store.
    let value_dtors: HashSet<TypeId> = tables
        .struct_values
        .intersection(tables.destructors)
        .copied()
        .collect();
    let reclaim_locals = local_reclaim::eligible_reassigned_locals(
        f,
        tables.facts,
        tables.returns_owned_fresh,
        &moved_out,
        &value_dtors,
    );
    let reclaim_flow_sites = local_reclaim::flow_extra_sites(
        f,
        tables.facts,
        tables.returns_owned_fresh,
        &moved_out,
        &value_dtors,
    );
    // Read off the source, before the entry bindings below exist — which is
    // what makes "the body hands this parameter on" a statement about what the
    // author wrote.
    let owned_params = own_params::owned_param_verdicts(f);
    let released_by_name = withheld_by_name(f, &moved_out);
    // Read off the body before a single cleanup is inserted: the walk below
    // asks which appearances the *author* wrote, and a synthesised release
    // naming the buffer is not one of them.
    let sole_object_owners = elem_ownership::sole_object_owners(
        f,
        tables.facts,
        tables.returns_owned_fresh,
        tables.destructors,
    );
    let mut walker = Walker {
        ids,
        scopes: Vec::new(),
        next_scope_serial: ScopeSerial(0),
        self_param: f.receiver_param(),
        adopted_params: HashSet::new(),
        local_tys,
        errors,
        fn_span: f.span,
        dtor_elided_containers,
        loop_scope_depth: Vec::new(),
        decl_scope: HashMap::new(),
        handed_on: HashSet::new(),
        field_aliases: HashMap::new(),
        handle_teardowns: tables.handle_teardowns,
        destructors: tables.destructors,
        // Locals the body writes after their declaration. A `StackDtor` is
        // registered against a *local*, and codegen runs it over whatever that
        // local holds at scope exit — see `stack_alloc_class_with_dtor`.
        rebound_locals,
        // Seeded past every existing id so a hoisted return temp (the
        // `Return` arm of `handle_stmt`) can't collide with a binding the
        // body already uses.
        owning_enums: tables.owning_enums,
        struct_values: tables.struct_values,
        sole_use_temps: sole_use_temps::SoleUseTemps::of(f),
        minter: LocalMinter::for_function(f),
        releases: withheld_ledger(f, &released_by_name),
        facts: tables.facts,
        returns_owned_fresh: tables.returns_owned_fresh,
        returns_owned_closure: tables.returns_owned_closure,
        native_fns: tables.native_fns,
        opaque_returns: tables.opaque_returns,
        unwind_stamps,
        reclaim_locals,
        reclaim_flow_sites,
        sole_object_owners,
    };
    // Every `own` parameter's verdict, filed against its backing before the
    // walk: a withholding for one the body hands on, a claim plus its entry
    // binding for one this scope solely owns. The binding is a declaration like
    // any other, so the ordinary path files the release and the ordinary scope
    // stack emits it at every exit — returns, fall-through and the unwind edge
    // alike.
    let entry = walker.file_owned_params(&owned_params);
    if !entry.is_empty() {
        f.body.stmts.splice(0..0, entry);
    }
    walker.rewrite_block(&mut f.body);
    // Register any return-value temps minted during the walk so codegen
    // allocates a slot for them and the later analyses see them.
    walker.minter.commit_to(f);
}

pub(super) struct Walker<'a> {
    pub(super) ids: &'a mut NodeIdAllocator,
    /// The receiver's parameter id, when this function has one — what makes
    /// `self` resolve to the same [`Backed::Param`] name as the parameter it
    /// is. `None` for a free function, where `SelfExpr` cannot appear.
    pub(super) self_param: Option<axle_hir::ParamId>,
    /// The entry bindings minted for [`sole_owned_params`] — the locals whose
    /// initialiser is a bare `own` parameter this scope is the sole owner of.
    /// `register_owned_object_cleanup` reads it: an object reaching it through
    /// one of these carries a provenance the initialiser's *shape* cannot show,
    /// a bare parameter being neither an allocation nor a call.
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
    /// `LocalId → type` lookup used by `emit_dec` to pick each binding's
    /// cleanup shape. A map (not a `Vec`) so the emit-time lookup is O(1)
    /// rather than a linear scan per dec (O(n²) over a function's decs).
    pub(super) local_tys: HashMap<LocalId, HirType>,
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
    /// Projection-alias locals of an owned-array field (`let old = self.f`).
    /// Reassigning `self.f` abandons that buffer, so the alias is promoted to
    /// its sole owner and freed at scope exit (`promote_field_aliases`).
    pub(in crate::hir_passes::drop_insertion) field_aliases:
        HashMap<(PlaceRoot, u32), FieldReaders>,
    /// Per handle-class `TypeId` → its native `close` teardown `FunctionId`.
    /// A `let` of a handle class in this map registers a scope-exit
    /// `CloseStdlibHandle`; one absent from it is left un-closed (a leak,
    /// never a double-free). The resolved id is copied onto the emitted
    /// statement so codegen needs no second lookup.
    pub(super) handle_teardowns: &'a HashMap<TypeId, FunctionId>,
    /// Class `TypeId`s that own a user destructor. Read at array
    /// cleanup classification time to decide between
    /// `RefcountDec` (for `Shared<U>` elements) and
    /// `DtorThenFree(class)` (for `User<class>` elements with
    /// `~class()`).
    pub(super) destructors: &'a HashSet<TypeId>,
    /// `LocalId.0` of every local the body assigns to after its declaration.
    ///
    /// A scope-exit destructor is registered against a **local**, but codegen
    /// runs it over the value that local holds when the scope ends. For a local
    /// nothing rebinds those are the same object; for a rebound one they are
    /// not, and the destructor runs over storage this declaration never
    /// allocated — possibly of another tier entirely.
    pub(super) rebound_locals: std::collections::HashSet<u32>,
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
    /// The `string` temps this function parked a producer in, whose value a
    /// struct literal may take over — see [`sole_use_temps`].
    pub(super) sole_use_temps: sole_use_temps::SoleUseTemps,
    /// Mints hoisted return-value temps — checked, seeded past every existing
    /// local in [`rewrite_function`] — and buffers them until the walk ends,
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
    pub(in crate::hir_passes::drop_insertion) releases:
        ReleaseLedger<Backed, ReleasePlan, Withheld>,
    /// Shared callee argument-ownership facts (resolution + per-param
    /// ownership), also used by the escape passes. Lets the `Return`
    /// handler tell a borrowed argument (which the callee cannot hand
    /// back) from one that may alias the returned value, and resolves a
    /// `Call`-init method receiver to its `FunctionId` so
    /// [`Self::call_returns_fresh_owned`] can consult `returns_owned_fresh`.
    pub(super) facts: &'a OwnershipFacts,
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
    /// `FunctionId.0` of every bodiless function — a shim, or a stdlib method
    /// compiled into `stdlib.bc`. Read with [`Self::opaque_returns`] by
    /// `acquisition_of` to tell a shim minting a handle from a method handing
    /// one back off its receiver.
    pub(super) native_fns: &'a HashSet<u32>,
    /// `FunctionId.0` of every stdlib method whose body returns a receiver
    /// field ([`HirProgram::stdlib_opaque_returns`]).
    pub(super) opaque_returns: &'a HashSet<u32>,
    /// Per-call-site owned-local cleanup snapshots (program-wide), keyed
    /// by the `Call` expression's `HirNodeId`. Written by
    /// [`Self::stamp_throwing_calls`]; drained into
    /// `HirProgram::call_site_unwind_cleanups` after the walk.
    pub(super) unwind_stamps: &'a mut HashMap<HirNodeId, Vec<HirStmt>>,
    /// Reassigned owned locals whose superseded value is safe to reclaim
    /// before EVERY overwrite — the flow-insensitive floor
    /// ([`local_reclaim::eligible_reassigned_locals`]). At a `s = V` store of
    /// such a local `handle_stmt` prepends `mk_dec_stmt(s)`, freeing the old
    /// value; scope-exit frees the final one — a disjoint set.
    pub(super) reclaim_locals: HashSet<LocalId>,
    /// Flow-sensitive EXTRA reclaim sites (assignment-expression ids): stores
    /// where a local aliased elsewhere is nonetheless uniquely owned
    /// ([`local_reclaim::flow_extra_sites`], solved with the kernel
    /// `forward_dataflow`). Reclaimed like a floor local, keyed per store.
    pub(super) reclaim_flow_sites: HashSet<HirNodeId>,
    /// Locals whose `T[]` slots hold objects nothing else can reach
    /// ([`elem_ownership::sole_object_owners`]).
    ///
    /// This is the evidence `ArrayElementCleanup::classify` requires before it
    /// will name a `DtorThenFree`, and a binding absent from it gets a buffer
    /// free with its slots abandoned — a leak, never a second `free` on an
    /// object another owner still holds. The per-slot walk is the one release
    /// path [`Self::releases`] cannot arbitrate: a slot's pointer is a runtime
    /// value, so no claim can be filed against it and the arity has to be
    /// proven about the buffer instead.
    pub(super) sole_object_owners: HashSet<LocalId>,
}

/// Which block a cleanup frame is.
///
/// A newtype and not a bare `u32`, because it is an identifier and travels
/// beside one: `register_cleanup_in(local, serial)` takes a `LocalId` and this,
/// and two bare integers in that position are a swap the compiler would accept
/// and nothing would report — a release registered against the wrong block is
/// a free on a path that never made the allocation.
///
/// Minted in the order blocks are entered and never reused within one function
/// walk, so "is that block still open" is a lookup rather than an assumption
/// about depth: a sibling block reopens at the same depth.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(super) struct ScopeSerial(pub(super) u32);

impl ScopeSerial {
    /// The serial after this one.
    fn next(self) -> Self {
        ScopeSerial(self.0 + 1)
    }
}

/// One block's cleanup frame: which bindings it releases, and **which block it
/// is**.
///
/// The identity is the load-bearing half. A cleanup can be registered from
/// somewhere other than the declaration — a field store hands an abandoned
/// buffer to the local that still reads it — and the release then belongs to
/// *that local's* block, not to the one the store sits in. Depth alone cannot
/// say so: a sibling block reopens at the same depth, and registering there
/// releases a binding on a path that never wrote it.
pub(super) struct CleanupScope {
    pub(super) serial: ScopeSerial,
    /// What this block owes at exit, in registration order.
    pub(super) entries: Vec<CleanupEntry>,
}

/// One thing a block owes at exit.
///
/// The two kinds share one list because "which of them runs first" has
/// exactly one correct answer — **registration order, reversed** — and no
/// separate list can express it. A `defer` written after a declaration is,
/// by construction, code that may read what was declared, so it runs before
/// that binding is released; a declaration written after a `defer` creates a
/// resource that `defer` cannot name, so releasing it first is right. One
/// LIFO gives both.
#[derive(Debug, Clone)]
pub(super) enum CleanupEntry {
    /// A binding this block releases. The release *shape* is resolved at
    /// emit time from `local_tys` and the plan the ledger holds.
    Release(LocalId),
    /// The body of a source `defer`, taken over at its registration point.
    /// It is emitted at every exit this frame reaches, ahead of every
    /// release registered before it.
    Defer(Box<HirStmt>),
}

impl CleanupScope {
    /// The bindings this frame releases, in registration order — the view
    /// every caller that reasons about *locals* wants, with the deferred
    /// bodies filtered out.
    pub(super) fn releases(&self) -> impl DoubleEndedIterator<Item = LocalId> + '_ {
        self.entries.iter().filter_map(|e| match e {
            CleanupEntry::Release(id) => Some(*id),
            CleanupEntry::Defer(_) => None,
        })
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
        self.scopes.push(CleanupScope {
            serial: self.next_scope_serial,
            entries: Vec::new(),
        });
        self.next_scope_serial = self.next_scope_serial.next();

        let mut rewritten: Vec<HirStmt> = Vec::with_capacity(block.stmts.len() + 2);
        let stmts = std::mem::take(&mut block.stmts);
        for mut stmt in stmts {
            // Reach the value-position blocks (a `match` arm body, a block
            // expression) that `walk_stmt_rewrite` skips, so their owning
            // bindings get scope-exit cleanup. Each inner block is rewritten
            // through its own pushed scope frame (balanced), so this never
            // disturbs the enclosing scope stack.
            axle_hir::visitor::rewrite_value_blocks_in_stmt(self, &mut stmt);
            self.rewrite_stmt(stmt, &mut rewritten);
        }
        // The tail result may itself host a value-position block
        // (`fn f() { … match k { … } }`); clean those arm bodies too. The
        // enclosing-binding hoist for the result is handled by
        // `finalize_block_tail`.
        if let Some(result) = block.result.as_mut() {
            axle_hir::visitor::rewrite_value_blocks(self, result);
        }

        // A tail-position reassignment (`if { s = malloc }`, `{ …; s = m }`)
        // overwrites an owned local exactly like a statement-position one, and
        // is owed the same two steps in the same order: the ledger learns the
        // name moved, and only then does the reclaim decide whether the
        // superseded value still needs freeing here.
        //
        // Both, not one — when the tail yields nothing. A block whose last
        // statement is a store parks it in `result` rather than in `stmts`, so
        // `handle_stmt` never sees it, and `if (cond) { a = c; }` is that
        // shape. With the reclaim wired here and the ledger not, the store was
        // reclaimed but never recorded: the name kept the release of a buffer
        // it no longer reached, and on the path that took the branch it named
        // the same storage as the binding that also held one — two releases,
        // one buffer.
        //
        // A target declared in *this* block is the one exception, and
        // `defuse_tail_realiased_assigns` states why: the value being yielded
        // is the storage that store produced, so which of this block's
        // bindings still owes a release is settled by the escape reading in
        // `hoist_result_past_decs`, not by a move inside the ledger.
        if let Some(result) = block.result.as_ref() {
            if let Some(serial) = self.scopes.last().map(|s| s.serial) {
                self.defuse_tail_realiased_assigns(result, serial);
            }
            self.reclaim_reassigned_local(result, result.span, &mut rewritten);
        }

        self.finalize_block_tail(block, &mut rewritten);
        block.stmts = rewritten;
    }

    fn rewrite_stmt(&mut self, stmt: HirStmt, out: &mut Vec<HirStmt>) {
        self.handle_stmt(stmt, out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_common::Mutability;
    use axle_hir::{
        ArraySize, HirAllocStrategy, HirAllocation, HirAssignExpr, HirExpr, HirExprKind,
        HirFunction, HirLValue, HirLocal, HirNodeId, HirStmtKind, HirVariableDecl, TypeId,
    };

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn array_dyn_ty() -> HirType {
        HirType::Array {
            size: ArraySize::Dynamic,
            elem: Box::new(HirType::I32),
        }
    }

    fn array_local(id: u32) -> HirLocal {
        HirLocal {
            id: LocalId::new(id),
            name: format!("a{id}"),
            ty: array_dyn_ty(),
            span: sp(),
            ..Default::default()
        }
    }

    /// A tail-**result** re-aliasing assign `{ let a = A; let b = B; a = b }`
    /// frees **each** buffer exactly once — `A` at the store that displaces
    /// it, `B` once at scope exit through the name that ends up holding it.
    ///
    /// The count is per buffer and not a total, and that distinction is the
    /// whole point of this test. A total of one reads as "the shared buffer is
    /// not freed twice" and is equally "`A` is never freed at all": one free
    /// is what a leak and a correct single release look like from a tally. The restriction that produced it —
    /// `flow_extra_sites` declining every non-struct local whose stores are
    /// not all fresh — was kept in place *by* this test, so the guard was
    /// locking in the leak it was written to prevent. `.claude/roadmap`'s
    /// entry called the placement unsafe on the strength of it.
    ///
    /// What the emitted order actually is: the reclaim lands in the statement
    /// list, before `finalize_block_tail` hoists the result, so the free of
    /// `A` precedes the store that overwrites it. The escaping half is
    /// unchanged — `hoist_result_past_decs` still skips the binding the result
    /// reads (`collect_exit_escaping_locals`), which is what keeps `B` from
    /// being released under a caller.
    #[test]
    fn test_free_array_reassign_as_block_result_frees_each_buffer_once() {
        let (a, b) = (LocalId::new(0), LocalId::new(1));
        let assign = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            array_dyn_ty(),
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(a),
                value: Box::new(HirExpr::new(
                    HirNodeId::new(0),
                    sp(),
                    array_dyn_ty(),
                    HirExprKind::Local(b),
                )),
            }),
        );
        let f = HirFunction {
            name: "f".into(),
            return_type: HirType::Unit,
            body: HirBlock::with_result(vec![seed_array(0), seed_array(1)], assign, sp()),
            locals: vec![array_local(0), array_local(1)],
            span: sp(),
            ..Default::default()
        };
        let mut prog = HirProgram::new();
        prog.push_function(f);
        let mut errors = Vec::new();
        run_analysed(&mut prog, &mut errors);
        assert!(errors.is_empty(), "unexpected errors: {errors:?}");
        let freed = freed_pointers(&prog.functions[0].body);
        assert_eq!(
            freed,
            vec![a, a],
            "each of the two buffers is freed once, and both releases are \
             addressed through `a`: the first before the store that displaces \
             `a`'s own buffer, the second at scope exit on the buffer `a` then \
             holds. `b` is not released here — the result reads it, so \
             `hoist_result_past_decs` skips it."
        );
        assert_eq!(count_free_arrays(&prog.functions[0].body), 2);
        let _ = b;
    }

    fn shared_ty() -> HirType {
        HirType::HeapShared(Box::new(HirType::I32))
    }

    /// `fn f() : Shared<i32> { let s : Shared<i32> = SharedAlloc; s }`
    /// — the trailing `s` is the implicit return, so `s`'s ownership
    /// flows out to the caller. Codegen must NOT decrement its refcount
    /// at scope exit: the value the caller receives would then carry a
    /// count one too low, freeing it under the caller (use-after-free).
    fn function_yielding_owned_local() -> HirFunction {
        let s = LocalId::new(0);
        let alloc = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            shared_ty(),
            HirExprKind::SharedAlloc(HirAllocation {
                escape: Default::default(),
                ctor: Default::default(),
                ty: TypeId::new(1),
                args: vec![],
                strategy: HirAllocStrategy::default(),
                unwind: Default::default(),
            }),
        );
        let decl = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: s,
                name: "s".into(),
                ty: shared_ty(),
                init: Some(alloc),
                mutability: Mutability::Mutable,
            }),
            sp(),
        );
        let tail = HirExpr::new(HirNodeId::new(0), sp(), shared_ty(), HirExprKind::Local(s));
        HirFunction {
            name: "f".into(),
            return_type: shared_ty(),
            body: HirBlock::with_result(vec![decl], tail, sp()),
            locals: vec![HirLocal {
                id: s,
                name: "s".into(),
                ty: shared_ty(),
                span: sp(),
                ..Default::default()
            }],
            span: sp(),
            ..Default::default()
        }
    }

    /// Count the `RefcountDec` statements emitted in `block` (the shape
    /// `mk_dec_stmt` produces for a `Shared<T>` binding at scope exit).
    fn count_refcount_decs(block: &HirBlock) -> usize {
        block
            .stmts
            .iter()
            .filter(|s| match &s.kind {
                HirStmtKind::Expression(e) => {
                    matches!(e.kind, HirExprKind::RefcountDec { .. })
                }
                _ => false,
            })
            .count()
    }

    /// A block whose tail result *is* an owned local must transfer that
    /// binding to the caller, not free it under the hoisted temp.
    #[test]
    fn test_block_yielding_owned_local_emits_no_dec() {
        let mut prog = HirProgram::new();
        prog.push_function(function_yielding_owned_local());
        let mut errors = Vec::new();
        run_analysed(&mut prog, &mut errors);
        assert!(errors.is_empty(), "unexpected errors: {errors:?}");
        assert_eq!(
            count_refcount_decs(&prog.functions[0].body),
            0,
            "the returned owned local must not be decremented at scope exit"
        );
    }

    /// Count `RefcountDec` expressions anywhere in `block`, descending into
    /// value-position `Block` expressions (where a flattened arm body's dec
    /// lands).
    fn count_decs_deep(block: &HirBlock) -> usize {
        fn in_expr(e: &HirExpr) -> usize {
            match &e.kind {
                HirExprKind::RefcountDec { .. } => 1,
                HirExprKind::Block(b) => count_decs_deep(b),
                _ => 0,
            }
        }
        let stmt_decs: usize = block
            .stmts
            .iter()
            .map(|s| match &s.kind {
                HirStmtKind::Expression(e) => in_expr(e),
                HirStmtKind::VariableDecl(d) => d.init.as_ref().map_or(0, in_expr),
                _ => 0,
            })
            .sum();
        stmt_decs + block.result.as_ref().map_or(0, |r| in_expr(r))
    }

    /// A `Shared` binding declared inside a value-position block — the shape a
    /// `match` arm body `=> { let s = …; s.n }` lowers to — must be
    /// decremented exactly once. Before the value-block descent the inner `s`
    /// was invisible to `drop_insertion` (a silent leak); the rewriter now
    /// descends into the block and cleans it.
    #[test]
    fn test_value_block_owning_binding_gets_one_dec() {
        use axle_hir::HirFieldExpr;
        let s = LocalId::new(0);
        let n = LocalId::new(1);
        let alloc = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            shared_ty(),
            HirExprKind::SharedAlloc(HirAllocation {
                escape: Default::default(),
                ctor: Default::default(),
                ty: TypeId::new(1),
                args: vec![],
                strategy: HirAllocStrategy::default(),
                unwind: Default::default(),
            }),
        );
        let inner_decl = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: s,
                name: "s".into(),
                ty: shared_ty(),
                init: Some(alloc),
                mutability: Mutability::Mutable,
            }),
            sp(),
        );
        let field = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::Field(HirFieldExpr {
                receiver: Box::new(HirExpr::new(
                    HirNodeId::new(0),
                    sp(),
                    shared_ty(),
                    HirExprKind::Local(s),
                )),
                index: 0,
                origin: TypeId::new(1),
                load_attrs: Default::default(),
            }),
        );
        let value_block = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::Block(Box::new(HirBlock::with_result(
                vec![inner_decl],
                field,
                sp(),
            ))),
        );
        let n_decl = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: n,
                name: "n".into(),
                ty: HirType::I32,
                init: Some(value_block),
                mutability: Mutability::Mutable,
            }),
            sp(),
        );

        let mut prog = HirProgram::new();
        prog.push_function(HirFunction {
            name: "f".into(),
            return_type: HirType::I32,
            body: HirBlock::new(vec![n_decl], sp()),
            locals: vec![
                HirLocal {
                    id: s,
                    name: "s".into(),
                    ty: shared_ty(),
                    span: sp(),
                    ..Default::default()
                },
                HirLocal {
                    id: n,
                    name: "n".into(),
                    ty: HirType::I32,
                    span: sp(),
                    ..Default::default()
                },
            ],
            span: sp(),
            ..Default::default()
        });
        let mut errors = Vec::new();
        run_analysed(&mut prog, &mut errors);
        assert!(errors.is_empty(), "unexpected errors: {errors:?}");
        assert_eq!(
            count_decs_deep(&prog.functions[0].body),
            1,
            "the owning binding inside the value-block must be decremented once"
        );
    }

    fn dyn_array_ty() -> HirType {
        HirType::Array {
            size: ArraySize::Dynamic,
            elem: Box::new(HirType::I32),
        }
    }

    fn dyn_array_decl(local_id: u32, init: HirExpr) -> HirStmt {
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(local_id),
                name: format!("a{local_id}"),
                ty: dyn_array_ty(),
                init: Some(init),
                mutability: Mutability::Mutable,
            }),
            sp(),
        )
    }

    fn dyn_array_local_expr(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            dyn_array_ty(),
            HirExprKind::Local(LocalId::new(id)),
        )
    }

    fn dyn_array_hir_local(id: u32) -> HirLocal {
        HirLocal {
            id: LocalId::new(id),
            name: format!("a{id}"),
            ty: dyn_array_ty(),
            span: sp(),
            ..Default::default()
        }
    }

    /// `let a<id> = [..];` — a local holding a buffer this body obtained, so
    /// the aliases the tests below declare have a backing with a stated
    /// origin to collapse onto. A local read from nowhere has none, and the
    /// ledger grants it no release.
    fn seed_array(id: u32) -> HirStmt {
        dyn_array_decl(
            id,
            HirExpr::new(
                HirNodeId::new(0),
                sp(),
                dyn_array_ty(),
                HirExprKind::ArrayInit(Vec::new()),
            ),
        )
    }

    /// Which local each `FreeArray` in `block` releases, in emission order.
    ///
    /// The companion to `count_free_arrays`, and the one to reach for when the
    /// question is whether a *buffer* is freed twice. A tally cannot tell two
    /// buffers freed once each from one buffer freed twice, and reading it as
    /// if it could is how a leak got pinned as a safety property.
    fn freed_pointers(block: &HirBlock) -> Vec<LocalId> {
        block
            .stmts
            .iter()
            .filter_map(|s| match &s.kind {
                HirStmtKind::FreeArray { ptr, .. } => match &ptr.kind {
                    HirExprKind::Local(id) => Some(*id),
                    _ => None,
                },
                _ => None,
            })
            .collect()
    }

    fn count_free_arrays(block: &HirBlock) -> usize {
        block
            .stmts
            .iter()
            .filter(|s| matches!(s.kind, HirStmtKind::FreeArray { .. }))
            .count()
    }

    /// A dynamic `T[]` buffer (`FreeArray` path) aliased at the
    /// declaration (`let b = a`) must be freed exactly once: `b`'s init is
    /// a bare `Local`, so `peel_to_local` recognises it as an alias of the
    /// already-owned `a` and registers no second `FreeArray`. Before the
    /// symmetry fix this path consulted only `OriginMap` (blind to array
    /// buffers) and would register both → double-free.
    #[test]
    fn test_free_array_declaration_alias_freed_once() {
        // `a` is declared from a seeded local (id 9) and `b` from `a`: three
        // names, one buffer this body obtained.
        let a_decl = dyn_array_decl(0, dyn_array_local_expr(9));
        let b_decl = dyn_array_decl(1, dyn_array_local_expr(0));
        let mut prog = HirProgram::new();
        prog.push_function(HirFunction {
            name: "f".into(),
            return_type: HirType::I32,
            body: HirBlock::new(vec![seed_array(9), a_decl, b_decl], sp()),
            locals: vec![
                dyn_array_hir_local(0),
                dyn_array_hir_local(1),
                dyn_array_hir_local(9),
            ],
            span: sp(),
            ..Default::default()
        });
        let mut errors = Vec::new();
        run_analysed(&mut prog, &mut errors);
        assert!(errors.is_empty(), "unexpected errors: {errors:?}");
        assert_eq!(
            count_free_arrays(&prog.functions[0].body),
            1,
            "a declaration-aliased T[] buffer must be freed exactly once"
        );
    }

    /// The same aliasing declaration written `let b = *&a`. The two extra
    /// wrappers name the identical place, and before the shared
    /// [`axle_hir_facts::place::alias::peel_transparent`] they fell into
    /// `peel_to_local`'s `_` arm: `b` read as a fresh owner and the one
    /// buffer got a second `FreeArray` — a double free.
    #[test]
    fn test_free_array_declaration_alias_through_deref_of_addr_of_freed_once() {
        let a_decl = dyn_array_decl(0, dyn_array_local_expr(9));
        let addr_of = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            dyn_array_ty(),
            HirExprKind::AddrOf(Box::new(dyn_array_local_expr(0))),
        );
        let deref = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            dyn_array_ty(),
            HirExprKind::Deref(Box::new(addr_of)),
        );
        let b_decl = dyn_array_decl(1, deref);
        let mut prog = HirProgram::new();
        prog.push_function(HirFunction {
            name: "f".into(),
            return_type: HirType::I32,
            body: HirBlock::new(vec![seed_array(9), a_decl, b_decl], sp()),
            locals: vec![
                dyn_array_hir_local(0),
                dyn_array_hir_local(1),
                dyn_array_hir_local(9),
            ],
            span: sp(),
            ..Default::default()
        });
        let mut errors = Vec::new();
        run_analysed(&mut prog, &mut errors);
        assert!(errors.is_empty(), "unexpected errors: {errors:?}");
        assert_eq!(
            count_free_arrays(&prog.functions[0].body),
            1,
            "`let b = *&a` names one buffer and must free it exactly once"
        );
    }

    /// Two distinct dynamic `T[]` buffers each get their own `FreeArray`
    /// (the alias collapse must not over-merge unrelated buffers).
    #[test]
    fn test_free_array_distinct_buffers_each_freed() {
        let a_decl = dyn_array_decl(0, dyn_array_local_expr(8));
        let b_decl = dyn_array_decl(1, dyn_array_local_expr(9));
        let mut prog = HirProgram::new();
        prog.push_function(HirFunction {
            name: "f".into(),
            return_type: HirType::I32,
            body: HirBlock::new(vec![seed_array(8), seed_array(9), a_decl, b_decl], sp()),
            locals: vec![
                dyn_array_hir_local(0),
                dyn_array_hir_local(1),
                dyn_array_hir_local(8),
                dyn_array_hir_local(9),
            ],
            span: sp(),
            ..Default::default()
        });
        let mut errors = Vec::new();
        run_analysed(&mut prog, &mut errors);
        assert!(errors.is_empty(), "unexpected errors: {errors:?}");
        assert_eq!(
            count_free_arrays(&prog.functions[0].body),
            2,
            "two distinct T[] buffers must each be freed once"
        );
    }

    fn weak_ty() -> HirType {
        HirType::HeapWeak(Box::new(HirType::I32))
    }

    fn weak_decl(local_id: u32, init: HirExpr) -> HirStmt {
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(local_id),
                name: format!("w{local_id}"),
                ty: weak_ty(),
                init: Some(init),
                mutability: Mutability::Mutable,
            }),
            sp(),
        )
    }

    fn weak_local_expr(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            weak_ty(),
            HirExprKind::Local(LocalId::new(id)),
        )
    }

    fn weak_hir_local(id: u32) -> HirLocal {
        HirLocal {
            id: LocalId::new(id),
            name: format!("w{id}"),
            ty: weak_ty(),
            span: sp(),
            ..Default::default()
        }
    }

    /// `let w<id> = downgrade(s);` — a weak reference this body minted.
    fn seed_weak(id: u32) -> HirStmt {
        let shared = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            shared_ty(),
            HirExprKind::Local(LocalId::new(100)),
        );
        weak_decl(
            id,
            HirExpr::new(
                HirNodeId::new(0),
                sp(),
                weak_ty(),
                HirExprKind::Downgrade(Box::new(shared)),
            ),
        )
    }

    fn count_weak_decs(block: &HirBlock) -> usize {
        block
            .stmts
            .iter()
            .filter(|s| match &s.kind {
                HirStmtKind::Expression(e) => matches!(e.kind, HirExprKind::WeakDec(_)),
                _ => false,
            })
            .count()
    }

    /// `let w2 = w1;` between two `Weak<T>` locals must emit exactly one
    /// `WeakDec` — a weak reference has no `WeakInc` to balance an alias,
    /// so a per-alias dec would decrement the weak count `downgrade`
    /// raised only once, underflowing it (release: wrap-to-`u32::MAX`
    /// leak; debug: runtime tripwire abort). The weak slot is collapsed
    /// like an array buffer. Guards the S1 weak-alias double-decrement.
    #[test]
    fn test_weak_declaration_alias_decremented_once() {
        // `w0` is declared from a seeded weak (id 9); `w1` aliases `w0`.
        let w0_decl = weak_decl(0, weak_local_expr(9));
        let w1_decl = weak_decl(1, weak_local_expr(0));
        let mut prog = HirProgram::new();
        prog.push_function(HirFunction {
            name: "f".into(),
            return_type: HirType::I32,
            body: HirBlock::new(vec![seed_weak(9), w0_decl, w1_decl], sp()),
            locals: vec![weak_hir_local(0), weak_hir_local(1), weak_hir_local(9)],
            span: sp(),
            ..Default::default()
        });
        let mut errors = Vec::new();
        run_analysed(&mut prog, &mut errors);
        assert!(errors.is_empty(), "unexpected errors: {errors:?}");
        assert_eq!(
            count_weak_decs(&prog.functions[0].body),
            1,
            "a declaration-aliased Weak slot must be decremented exactly once"
        );
    }

    /// Two distinct `Weak<T>` slots each get their own `WeakDec` (the weak
    /// collapse must not over-merge unrelated slots).
    #[test]
    fn test_weak_distinct_slots_each_decremented() {
        let w0_decl = weak_decl(0, weak_local_expr(8));
        let w1_decl = weak_decl(1, weak_local_expr(9));
        let mut prog = HirProgram::new();
        prog.push_function(HirFunction {
            name: "f".into(),
            return_type: HirType::I32,
            body: HirBlock::new(vec![seed_weak(8), seed_weak(9), w0_decl, w1_decl], sp()),
            locals: vec![
                weak_hir_local(0),
                weak_hir_local(1),
                weak_hir_local(8),
                weak_hir_local(9),
            ],
            span: sp(),
            ..Default::default()
        });
        let mut errors = Vec::new();
        run_analysed(&mut prog, &mut errors);
        assert!(errors.is_empty(), "unexpected errors: {errors:?}");
        assert_eq!(
            count_weak_decs(&prog.functions[0].body),
            2,
            "two distinct Weak slots must each be decremented once"
        );
    }

    /// Build `-(w<target> = w<src>)` — a reassignment nested inside a larger
    /// expression statement, so only the nested-`Assign` walk can reach it. A
    /// value-position block is unavailable at the statement level, which is why
    /// the wrapper is a unary.
    fn nested_weak_reassign(target: u32, src: u32) -> HirStmt {
        use axle_hir::{HirAssignExpr, HirLValue};
        let assign = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            weak_ty(),
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(LocalId::new(target)),
                value: Box::new(weak_local_expr(src)),
            }),
        );
        HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(
                HirNodeId::new(0),
                sp(),
                HirType::Unit,
                HirExprKind::Unary(axle_hir::HirUnaryExpr {
                    op: axle_hir::UnaryOp::Neg,
                    operand: Box::new(assign),
                }),
            )),
            sp(),
        )
    }

    /// A nested reassignment is reached by the walk.
    ///
    /// `w0` and `w1` each name their own weak slot and each hold its dec. The
    /// store makes `w0` name `w1`'s, and nothing is left naming the slot `w0`
    /// held — abandoned, so its dec cannot be emitted by anyone and the weak
    /// count stays raised. A leak, and the side to be wrong on: a dec too many
    /// underflows a count `downgrade` raised once (release: wrap to `u32::MAX`;
    /// debug: a runtime tripwire).
    ///
    /// The count is what makes this test say something. An assign the nested
    /// walk never reached would leave both decs standing, so **2** is the
    /// failure this pins and **1** is the walk having seen the store.
    #[test]
    fn test_weak_nested_reassignment_is_reached_by_the_walk() {
        let mut prog = HirProgram::new();
        prog.push_function(HirFunction {
            name: "f".into(),
            return_type: HirType::Unit,
            body: HirBlock::new(
                vec![seed_weak(0), seed_weak(1), nested_weak_reassign(0, 1)],
                sp(),
            ),
            locals: vec![weak_hir_local(0), weak_hir_local(1)],
            span: sp(),
            ..Default::default()
        });
        let mut errors = Vec::new();
        run_analysed(&mut prog, &mut errors);
        assert!(errors.is_empty(), "unexpected errors: {errors:?}");
        assert_eq!(
            count_weak_decs(&prog.functions[0].body),
            1,
            "the store was seen: the slot the moved name left has no name to dec it"
        );
    }

    /// A reassignment does not take an unrelated slot's dec with it.
    ///
    /// `w0` reads slot 8 and `w1` reads slot 9; `w0 = w1` moves *one name*. In
    /// machine terms slot 8 is untouched — local 8 still holds its handle — so
    /// its dec is still owed, and this is the same program as
    /// [`test_weak_distinct_slots_each_decremented`] with one store added. A
    /// store cannot remove a dec from a slot it never wrote.
    ///
    /// Merging the two names instead — the operation a *declaration* calls for
    /// — absorbed slot 8's whole backing into slot 9's, and slot 8's dec was
    /// superseded: the weak count it raised was never lowered (ledger
    /// §0.0.18). [`test_weak_declaration_alias_decremented_once`] is the other
    /// half of the pair, and the two must not answer the same way.
    #[test]
    fn test_weak_reassignment_leaves_an_unrelated_slot_decremented() {
        let mut prog = HirProgram::new();
        prog.push_function(HirFunction {
            name: "f".into(),
            return_type: HirType::Unit,
            body: HirBlock::new(
                vec![
                    seed_weak(8),
                    seed_weak(9),
                    weak_decl(0, weak_local_expr(8)),
                    weak_decl(1, weak_local_expr(9)),
                    nested_weak_reassign(0, 1),
                ],
                sp(),
            ),
            locals: vec![
                weak_hir_local(0),
                weak_hir_local(1),
                weak_hir_local(8),
                weak_hir_local(9),
            ],
            span: sp(),
            ..Default::default()
        });
        let mut errors = Vec::new();
        run_analysed(&mut prog, &mut errors);
        assert!(errors.is_empty(), "unexpected errors: {errors:?}");
        assert_eq!(
            count_weak_decs(&prog.functions[0].body),
            2,
            "each weak slot keeps the dec it is owed; the store moved a name, not a slot"
        );
    }

    /// A stdlib handle-class type (`HirType::User`); `TypeId(5)` is
    /// registered as a handle class with a `close` teardown in the tests
    /// below, so a `let` of it collapses aliases onto a single owner.
    fn handle_ty() -> HirType {
        HirType::User(TypeId::new(5))
    }

    fn handle_decl(local_id: u32, init: HirExpr) -> HirStmt {
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(local_id),
                name: format!("h{local_id}"),
                ty: handle_ty(),
                init: Some(init),
                mutability: Mutability::Mutable,
            }),
            sp(),
        )
    }

    fn handle_local_expr(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            handle_ty(),
            HirExprKind::Local(LocalId::new(id)),
        )
    }

    fn handle_hir_local(id: u32) -> HirLocal {
        HirLocal {
            id: LocalId::new(id),
            name: format!("h{id}"),
            ty: handle_ty(),
            span: sp(),
            ..Default::default()
        }
    }

    /// `let h<id> = new Handle(..);` — a registry index the runtime minted
    /// for this body, the shape `new Pattern(..)` lowers to.
    fn seed_handle(id: u32) -> HirStmt {
        handle_decl(
            id,
            HirExpr::new(
                HirNodeId::new(0),
                sp(),
                handle_ty(),
                HirExprKind::HeapAlloc(axle_hir::HirAllocation {
                    escape: Default::default(),
                    ctor: Default::default(),
                    ty: TypeId::new(5),
                    args: vec![],
                    strategy: Default::default(),
                    unwind: Default::default(),
                }),
            ),
        )
    }

    fn count_close_handles(block: &HirBlock) -> usize {
        block
            .stmts
            .iter()
            .filter(|s| matches!(s.kind, HirStmtKind::CloseStdlibHandle { .. }))
            .count()
    }

    /// Register `TypeId(5)` as a handle class with a `close` teardown so the
    /// handle branch of `handle_variable_decl` fires for `handle_ty()` locals.
    fn prog_with_handle_class(f: HirFunction) -> HirProgram {
        let mut prog = HirProgram::new();
        prog.add_stdlib_handle_class(TypeId::new(5));
        prog.add_stdlib_handle_teardown(TypeId::new(5), FunctionId::new(0));
        prog.push_function(f);
        prog
    }

    /// `let h1 = h0;` between two handle-class locals emits exactly one
    /// `CloseStdlibHandle` — a handle is a shared scalar `i64` registry
    /// index, so a per-alias `close` would release the same slot twice
    /// (`handles::release` = `Box::from_raw`, a double-free). `h1`'s init is
    /// a bare `Local` read of the already-owned `h0`, so `peel_to_local`
    /// recognises the alias and registers no second teardown. Guards the
    /// B4 handle-alias double-free (the SIGSEGV family).
    #[test]
    fn test_handle_declaration_alias_closed_once() {
        // `h0` is declared from a seeded handle (id 9); `h1` aliases `h0`.
        let h0_decl = handle_decl(0, handle_local_expr(9));
        let h1_decl = handle_decl(1, handle_local_expr(0));
        let f = HirFunction {
            name: "f".into(),
            return_type: HirType::I32,
            body: HirBlock::new(vec![seed_handle(9), h0_decl, h1_decl], sp()),
            locals: vec![
                handle_hir_local(0),
                handle_hir_local(1),
                handle_hir_local(9),
            ],
            span: sp(),
            ..Default::default()
        };
        let mut prog = prog_with_handle_class(f);
        let mut errors = Vec::new();
        run_analysed(&mut prog, &mut errors);
        assert!(errors.is_empty(), "unexpected errors: {errors:?}");
        assert_eq!(
            count_close_handles(&prog.functions[0].body),
            1,
            "a declaration-aliased handle must be closed exactly once, not once per alias"
        );
    }

    /// A three-deep chain `let h1 = h0; let h2 = h1;` still collapses to a
    /// single `CloseStdlibHandle`: every alias claims the backing slot, so
    /// the chain never re-registers a second close however long it grows.
    #[test]
    fn test_handle_alias_chain_closed_once() {
        let h0_decl = handle_decl(0, handle_local_expr(9));
        let h1_decl = handle_decl(1, handle_local_expr(0));
        let h2_decl = handle_decl(2, handle_local_expr(1));
        let f = HirFunction {
            name: "f".into(),
            return_type: HirType::I32,
            body: HirBlock::new(vec![seed_handle(9), h0_decl, h1_decl, h2_decl], sp()),
            locals: vec![
                handle_hir_local(0),
                handle_hir_local(1),
                handle_hir_local(2),
                handle_hir_local(9),
            ],
            span: sp(),
            ..Default::default()
        };
        let mut prog = prog_with_handle_class(f);
        let mut errors = Vec::new();
        run_analysed(&mut prog, &mut errors);
        assert!(errors.is_empty(), "unexpected errors: {errors:?}");
        assert_eq!(
            count_close_handles(&prog.functions[0].body),
            1,
            "an aliasing chain of handle locals must collapse to one close"
        );
    }

    /// Two distinct handles each get their own `CloseStdlibHandle` — the
    /// collapse must not over-merge unrelated registry slots.
    #[test]
    fn test_handle_distinct_slots_each_closed() {
        let h0_decl = handle_decl(0, handle_local_expr(8));
        let h1_decl = handle_decl(1, handle_local_expr(9));
        let f = HirFunction {
            name: "f".into(),
            return_type: HirType::I32,
            body: HirBlock::new(vec![seed_handle(8), seed_handle(9), h0_decl, h1_decl], sp()),
            locals: vec![
                handle_hir_local(0),
                handle_hir_local(1),
                handle_hir_local(8),
                handle_hir_local(9),
            ],
            span: sp(),
            ..Default::default()
        };
        let mut prog = prog_with_handle_class(f);
        let mut errors = Vec::new();
        run_analysed(&mut prog, &mut errors);
        assert!(errors.is_empty(), "unexpected errors: {errors:?}");
        assert_eq!(
            count_close_handles(&prog.functions[0].body),
            2,
            "two distinct handles must each be closed once"
        );
    }

    /// A handle class with NO registered `close` teardown is never
    /// auto-closed (a leak, the memory-safe direction) — no
    /// `CloseStdlibHandle` is emitted, so a naive per-local teardown can
    /// never double-free it.
    #[test]
    fn test_handle_without_teardown_is_not_closed() {
        let h0_decl = handle_decl(0, handle_local_expr(9));
        let f = HirFunction {
            name: "f".into(),
            return_type: HirType::I32,
            body: HirBlock::new(vec![h0_decl], sp()),
            locals: vec![handle_hir_local(0), handle_hir_local(9)],
            span: sp(),
            ..Default::default()
        };
        // Register the class as a handle class but with NO teardown.
        let mut prog = HirProgram::new();
        prog.add_stdlib_handle_class(TypeId::new(5));
        prog.push_function(f);
        let mut errors = Vec::new();
        run_analysed(&mut prog, &mut errors);
        assert!(errors.is_empty(), "unexpected errors: {errors:?}");
        assert_eq!(
            count_close_handles(&prog.functions[0].body),
            0,
            "a handle class with no close teardown must not be auto-closed"
        );
    }

    fn box_owned_ty() -> HirType {
        HirType::HeapOwned(Box::new(HirType::User(TypeId::new(1))))
    }

    /// `fn make() : own T { return new T(); }` — the sole return is a
    /// fresh `new T()`, so `run` stamps `returns_fresh_alloc = true`, the
    /// signal codegen reads to emit return-position `noalias`.
    #[test]
    fn test_returns_fresh_alloc_factory_is_stamped_true() {
        let alloc = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            box_owned_ty(),
            HirExprKind::HeapAlloc(HirAllocation {
                escape: Default::default(),
                ctor: Default::default(),
                ty: TypeId::new(1),
                args: vec![],
                strategy: HirAllocStrategy::default(),
                unwind: Default::default(),
            }),
        );
        let f = HirFunction {
            name: "make".into(),
            return_type: box_owned_ty(),
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Return(Some(alloc)), sp())],
                sp(),
            ),
            span: sp(),
            ..Default::default()
        };
        let mut prog = HirProgram::new();
        prog.push_function(f);
        let mut errors = Vec::new();
        run_analysed(&mut prog, &mut errors);
        assert!(errors.is_empty(), "unexpected errors: {errors:?}");
        assert!(
            *prog.functions[0].returns_fresh_alloc,
            "a factory returning `new T()` must be stamped returns_fresh_alloc"
        );
        // The provenance is what decides the invalidation group: a claim
        // resting on where the returns sit must fall back to `false` when a
        // transformation re-routes them, and only a named rule does that.
        assert_eq!(
            prog.functions[0].returns_fresh_alloc,
            axle_hir::Stamped::new(
                true,
                axle_hir::PassId::DropInsertion,
                axle_hir::Reason::EveryReturnPathFreshAlloc
            ),
            "a proven freshness must name the rule it was proved under"
        );
    }

    /// `fn id(p : own T) : own T { return p; }` — a move-through return
    /// aliases the caller's pointer, so `run` must leave
    /// `returns_fresh_alloc = false`: stamping `noalias` there would
    /// miscompile.
    #[test]
    fn test_returns_fresh_alloc_move_through_is_stamped_false() {
        let param_read = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            box_owned_ty(),
            HirExprKind::Param(axle_hir::ParamId::new(0)),
        );
        let f = HirFunction {
            name: "id".into(),
            return_type: box_owned_ty(),
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Return(Some(param_read)), sp())],
                sp(),
            ),
            span: sp(),
            ..Default::default()
        };
        let mut prog = HirProgram::new();
        prog.push_function(f);
        let mut errors = Vec::new();
        run_analysed(&mut prog, &mut errors);
        assert!(errors.is_empty(), "unexpected errors: {errors:?}");
        assert!(
            !*prog.functions[0].returns_fresh_alloc,
            "a move-through return must not be stamped returns_fresh_alloc"
        );
        assert_eq!(
            prog.functions[0].returns_fresh_alloc,
            axle_hir::Stamped::conservative(false),
            "an unproven freshness reads as the default, under no rule"
        );
    }

    /// A program holding one call (node 10) and one allocation (node 20), each
    /// a throwing site the table can key.
    fn program_with_two_throwing_sites() -> HirProgram {
        let call = HirExpr::new(
            HirNodeId::new(10),
            sp(),
            HirType::I32,
            HirExprKind::Call(axle_hir::HirCallExpr {
                target: axle_hir::HirCallTarget::Function(FunctionId::new(0)),
                args: vec![],
                callee_span: sp(),
                effect: Default::default(),
            }),
        );
        let alloc = HirExpr::new(
            HirNodeId::new(20),
            sp(),
            box_owned_ty(),
            HirExprKind::HeapAlloc(HirAllocation {
                escape: Default::default(),
                ctor: Default::default(),
                ty: TypeId::new(1),
                args: vec![],
                strategy: HirAllocStrategy::default(),
                unwind: Default::default(),
            }),
        );
        let mut prog = HirProgram::new();
        prog.push_function(HirFunction {
            name: "f".into(),
            body: HirBlock::new(
                vec![
                    HirStmt::new(HirStmtKind::Expression(call), sp()),
                    HirStmt::new(HirStmtKind::Expression(alloc), sp()),
                ],
                sp(),
            ),
            span: sp(),
            ..Default::default()
        });
        prog
    }

    /// A one-statement cleanup list, standing in for a scope-exit release.
    fn one_cleanup() -> Vec<HirStmt> {
        vec![HirStmt::new(HirStmtKind::Break, sp())]
    }

    /// A `Call` node must come out carrying the same list the table holds for
    /// it — that equality is what lets a reader consult the node alone. An
    /// unwind edge replaying a different list leaks the frame's owned locals.
    #[test]
    fn test_stamp_node_unwind_cleanups_copies_the_table_entry_onto_a_call() {
        let mut prog = program_with_two_throwing_sites();
        let mut stamps: HashMap<HirNodeId, Vec<HirStmt>> = HashMap::new();
        stamps.insert(HirNodeId::new(10), one_cleanup());
        stamp_node_unwind_cleanups(&mut prog, &stamps);
        let HirStmtKind::Expression(e) = &prog.functions[0].body.stmts[0].kind else {
            unreachable!("the fixture's first statement is the call");
        };
        let HirExprKind::Call(c) = &e.kind else {
            unreachable!("the fixture's first expression is a call");
        };
        assert_eq!(c.effect.unwind_cleanups().len(), 1);
    }

    /// A call the table names nothing for keeps an empty list and allocates no
    /// site summary — the shape a frame with no live owned local produces.
    #[test]
    fn test_stamp_node_unwind_cleanups_leaves_an_unnamed_call_empty() {
        let mut prog = program_with_two_throwing_sites();
        stamp_node_unwind_cleanups(&mut prog, &HashMap::new());
        let HirStmtKind::Expression(e) = &prog.functions[0].body.stmts[0].kind else {
            unreachable!("the fixture's first statement is the call");
        };
        let HirExprKind::Call(c) = &e.kind else {
            unreachable!("the fixture's first expression is a call");
        };
        assert!(c.effect.unwind_cleanups().is_empty());
        assert!(
            c.effect.site.is_none(),
            "an unstamped call allocates nothing"
        );
    }

    /// A constructor allocation is a throwing site the table keys, and it
    /// carries the same list on the node. The equality with the table entry is
    /// the guard that makes dropping the table safe: a node carrying a shorter
    /// list would replay fewer cleanups on the post-ctor unwind edge and leak
    /// the frame's owned locals.
    #[test]
    fn test_stamp_node_unwind_cleanups_reaches_an_allocation_site() {
        let mut prog = program_with_two_throwing_sites();
        let mut stamps: HashMap<HirNodeId, Vec<HirStmt>> = HashMap::new();
        stamps.insert(HirNodeId::new(20), one_cleanup());
        stamp_node_unwind_cleanups(&mut prog, &stamps);
        let HirStmtKind::Expression(e) = &prog.functions[0].body.stmts[1].kind else {
            unreachable!("the fixture's second statement is the allocation");
        };
        let HirExprKind::HeapAlloc(a) = &e.kind else {
            unreachable!("the fixture's second expression is a heap allocation");
        };
        assert_eq!(
            a.unwind.cleanups().len(),
            stamps[&HirNodeId::new(20)].len(),
            "the allocation node must carry exactly the table's list"
        );
    }

    /// An allocation the table names nothing for stays unstamped, so its unwind
    /// edge replays nothing — the conservative direction (a leak on the
    /// throwing path, never a second release).
    #[test]
    fn test_stamp_node_unwind_cleanups_leaves_an_unnamed_allocation_unstamped() {
        let mut prog = program_with_two_throwing_sites();
        stamp_node_unwind_cleanups(&mut prog, &HashMap::new());
        let HirStmtKind::Expression(e) = &prog.functions[0].body.stmts[1].kind else {
            unreachable!("the fixture's second statement is the allocation");
        };
        let HirExprKind::HeapAlloc(a) = &e.kind else {
            unreachable!("the fixture's second expression is a heap allocation");
        };
        assert!(a.unwind.is_empty());
    }

    /// A confined `new T()` local inside an `async fn` gets its scope-exit
    /// cleanup.
    ///
    /// The body is the one the promotion always declines — a stack slot dies at
    /// every suspend-return — so the local NEVER becomes `StackAlloc`. Reading
    /// the surviving shape as "already escaped, some other owner frees it" is
    /// therefore a leak here, every time. The stamp is what makes the answer
    /// the same in a body the promotion covers and one it does not.
    #[test]
    fn test_async_fn_confined_heap_alloc_registers_scope_exit_cleanup() {
        let alloc = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            box_owned_ty(),
            HirExprKind::HeapAlloc(HirAllocation {
                escape: axle_hir::AllocEscape::Confined,
                ctor: Default::default(),
                ty: TypeId::new(1),
                args: vec![],
                strategy: HirAllocStrategy::default(),
                unwind: Default::default(),
            }),
        );
        let decl = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(0),
                name: "r".into(),
                ty: box_owned_ty(),
                init: Some(alloc),
                mutability: Mutability::Mutable,
            }),
            sp(),
        );
        let f = HirFunction {
            name: "f".into(),
            is_async: true,
            return_type: HirType::Unit,
            body: HirBlock::new(vec![decl], sp()),
            locals: vec![HirLocal {
                id: LocalId::new(0),
                name: "r".into(),
                ty: box_owned_ty(),
                span: sp(),
                ..Default::default()
            }],
            span: sp(),
            ..Default::default()
        };
        let mut prog = HirProgram::new();
        prog.push_function(f);
        let mut errors = Vec::new();
        run_analysed(&mut prog, &mut errors);
        assert!(errors.is_empty(), "unexpected errors: {errors:?}");
        let has_drop = prog.functions[0]
            .body
            .stmts
            .iter()
            .any(|s| matches!(s.kind, HirStmtKind::DropOwnedObject { .. }));
        assert!(
            has_drop,
            "an async fn's bare `new T()` local must get a scope-exit \
             DropOwnedObject, not silently leak: {:?}",
            prog.functions[0].body.stmts
        );
    }

    /// A **stamped-escaping** allocation is not registered: some other owner
    /// frees it, and registering it too would double-free.
    #[test]
    fn test_sync_fn_escaping_heap_alloc_is_not_registered() {
        let mut prog = bare_heap_alloc_program(axle_hir::AllocEscape::Escapes);
        let mut errors = Vec::new();
        run_analysed(&mut prog, &mut errors);
        assert!(errors.is_empty(), "unexpected errors: {errors:?}");
        assert!(
            !has_drop_owned_object(&prog),
            "an escaping allocation is released by whoever it escaped to: {:?}",
            prog.functions[0].body.stmts
        );
    }

    /// A **stamped-confined** allocation is registered, in the very same shape.
    ///
    /// The two halves differ in the stamp and in nothing else — same body, same
    /// `HeapAlloc`, same optimisation level. That is the whole repair: the shape
    /// stopped being the fact. Reading it instead leaks thirteen samples
    /// wherever the promotion did not rewrite a confined allocation.
    #[test]
    fn test_sync_fn_confined_heap_alloc_is_registered() {
        let mut prog = bare_heap_alloc_program(axle_hir::AllocEscape::Confined);
        let mut errors = Vec::new();
        run_analysed(&mut prog, &mut errors);
        assert!(errors.is_empty(), "unexpected errors: {errors:?}");
        assert!(
            has_drop_owned_object(&prog),
            "a confined allocation is this scope's to release, promoted or not: {:?}",
            prog.functions[0].body.stmts
        );
    }

    /// An **unstamped** allocation is refused.
    ///
    /// Both readings are wrong once nothing has answered ("escaped" leaks
    /// thirteen samples, "still owned" double-frees eleven), so the pass says so
    /// instead of picking one. The three tests together carry the reading: the
    /// first two alone cannot separate "reads the stamp" from "reads something
    /// correlated with it", and this one cannot separate it from "always
    /// refuses".
    #[test]
    fn test_sync_fn_unstamped_heap_alloc_is_refused() {
        let mut prog = bare_heap_alloc_program(axle_hir::AllocEscape::Unproven);
        let mut errors = Vec::new();
        run_analysed(&mut prog, &mut errors);
        assert_eq!(
            errors.len(),
            1,
            "an allocation nothing answered for must be reported, not compiled: {errors:?}"
        );
        assert!(
            !has_drop_owned_object(&prog),
            "the reported fallback is the leak side, the safer of the two wrongs: {:?}",
            prog.functions[0].body.stmts
        );
    }

    /// The pass is refused outright when the analysis never ran — a schedule
    /// fault, distinct from one allocation nobody answered for.
    #[test]
    fn test_drop_insertion_is_refused_when_the_escape_analysis_did_not_run() {
        let mut prog = bare_heap_alloc_program(axle_hir::AllocEscape::Confined);
        let mut errors = Vec::new();
        run(&mut prog, &mut errors);
        assert_eq!(
            errors.len(),
            1,
            "a program the analysis never covered must be reported: {errors:?}"
        );
    }

    /// A sync function whose one local is a bare surviving `new T()` — the shape
    /// the tests above are about. Built once and parameterised on the verdict,
    /// so they differ in exactly that.
    fn bare_heap_alloc_program(escape: axle_hir::AllocEscape) -> HirProgram {
        let alloc = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            box_owned_ty(),
            HirExprKind::HeapAlloc(HirAllocation {
                escape,
                ctor: Default::default(),
                ty: TypeId::new(1),
                args: vec![],
                strategy: HirAllocStrategy::default(),
                unwind: Default::default(),
            }),
        );
        let decl = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(0),
                name: "r".into(),
                ty: box_owned_ty(),
                init: Some(alloc),
                mutability: Mutability::Mutable,
            }),
            sp(),
        );
        let f = HirFunction {
            name: "f".into(),
            is_async: false,
            return_type: HirType::Unit,
            body: HirBlock::new(vec![decl], sp()),
            locals: vec![HirLocal {
                id: LocalId::new(0),
                name: "r".into(),
                ty: box_owned_ty(),
                span: sp(),
                ..Default::default()
            }],
            span: sp(),
            ..Default::default()
        };
        let mut prog = HirProgram::new();
        prog.push_function(f);
        prog
    }

    /// Whether the first function carries a scope-exit `DropOwnedObject`.
    /// Run the pass on a fixture that *states* the precondition the real pipeline
    /// establishes: `escape_analyse` is mandatory, so every program reaching
    /// `drop_insertion` has the bit set. A hand-built one has it false — one of
    /// the two configurations the pass refuses — so leaving it implicit tests a
    /// pipeline that cannot happen.
    fn run_analysed(prog: &mut HirProgram, errors: &mut Vec<SemanticError>) {
        prog.analyses_run.escape_analysis = true;
        run(prog, errors);
    }

    fn has_drop_owned_object(prog: &HirProgram) -> bool {
        prog.functions[0]
            .body
            .stmts
            .iter()
            .any(|s| matches!(s.kind, HirStmtKind::DropOwnedObject { .. }))
    }
}
