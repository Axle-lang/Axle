//! The pass driver: compute every program-level fact once, then rewrite each
//! body under it.
//!
//! # Pipeline role
//!
//! Two phases, and the order between them is the point. First, under a **shared**
//! borrow of the whole program, the tables no single body can answer for itself
//! — the destructor registry, callee argument ownership, which functions return
//! a fresh owned object or a fresh heap-env closure, which fields are
//! single-owner. Then, under a **mutable** borrow, one pass over the functions
//! that inserts cleanup, reading those tables and never recomputing them.
//!
//! # Entry / exit invariants
//!
//! Entry: escape analysis has run (a missing verdict is reported, and the walk
//! falls back to leaking rather than to double-freeing). Exit: every body
//! carries its scope-exit releases, `returns_fresh_alloc` is stamped on every
//! function with a body, and `call_site_unwind_cleanups` holds one snapshot per
//! throwing site that had anything live to release.

use std::collections::{HashMap, HashSet};

use axle_diagnostics::Span;
use axle_hir::visitor::{self, HirStmtRewrite, HirVisitMut};
use axle_hir::{
    naming, FunctionId, HirExpr, HirFunction, HirFunctionKind, HirNodeId, HirProgram, HirStmt,
    HirType, HirTypeDef, LocalId, NodeIdAllocator, PassId, PointerNullability, Reason, Stamped,
    TypeId, TypeIndices,
};
use axle_hir_facts::cfg::unwind;
use axle_hir_facts::ownership::retention::OwnershipFacts;
use axle_hir_facts::ownership::strings::OwnedStringProducers;
use axle_hir_facts::place::writes;

use super::borrow_alias;
use super::closure_env::{compute_returns_owned_closure, ClosureEnvDrop};
use super::collectors::collect_owning_enums;
use super::field_plan::FieldPlan;
use super::field_store::FieldStoreRule;
use super::moved_out::{collect_moved_out, TeardownFacts};
use super::returns_fresh::{self, ReturnedStorage};
use super::scope::ScopeSerial;
use super::unwind_reach::Raised;
use super::walker::Walker;
use super::withheld::{withheld_by_name, withheld_ledger};
use super::{elem_ownership, first_store, local_reclaim, own_params, sole_use_temps};
use crate::error::SemanticError;
use crate::hir_passes::LocalMinter;

pub fn run(program: &mut HirProgram, errors: &mut Vec<SemanticError>) {
    // `escape_analyse` is `PassTier::Lower` and every boundary refuses a request
    // to leave a mandatory pass out, so a false bit is a schedule that ran wrong,
    // not a configuration. Nothing to accommodate it with either: with no stamp,
    // reading a surviving `HeapAlloc` as escaped leaks every confined allocation
    // and reading it as still owned double-frees every escaping one. The walk
    // below falls back to the leak side, the safer of the two wrongs, behind this
    // error.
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
    // Read before any body is rewritten: whether a field is single-owner is
    // asked of the stores the author wrote.
    let field_plan = FieldPlan::build(program, &facts, &returns_owned_fresh);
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
    // What a call to each function can raise, by `FunctionId.0` — read at a
    // raising site to ask which enclosing `try` receives it. Derived from the
    // declared `throws`, which is the only thing a call site can consult: the
    // callee's body is not this function's to read.
    let declared_throws: Vec<Raised> = program
        .functions
        .iter()
        .map(|f| Raised::from_declared(&f.throws))
        .collect();
    // The methods that hand a handle's registry index out as a bare `i64`
    // ([`naming::HANDLE_RAW_INDEX_METHOD`]). A body calling one has given the
    // index a holder no name reaches, so the scope withholds the release.
    let raw_index_fns: HashSet<u32> = program
        .functions
        .iter()
        .filter(|f| f.name == naming::HANDLE_RAW_INDEX_METHOD)
        .map(|f| f.id.0)
        .collect();
    // Which functions hand back a fresh heap-env closure (`make(): (i32)=>i32
    // { return (x)=>x+n; }`) — a caller binding the result owns the env.
    let returns_owned_closure = compute_returns_owned_closure(program);
    // The callees proven to hand back a fresh owned `string` buffer. Read at an
    // exit to tell a `string` result the callee minted from one it read out of
    // an operand — the borrower's operand must outlive the value.
    let strings = OwnedStringProducers::build(program);
    // Persist the per-function freshness verdict on the HIR so codegen can
    // stamp return-position `noalias` (a freshly-minted owned allocation
    // aliases nothing the caller already holds). Same SSOT the `Call`-init
    // teardown below consumes — one proof, two readers. Stamped for every
    // function (positional with `compute`'s output) before the rewrite loop
    // skips destructors / carried bodies.
    for (f, &storage) in program.functions.iter_mut().zip(returns_owned_fresh.iter()) {
        // A body-less declaration keeps the stamp its own compilation wrote:
        // this pass saw no return path to prove anything under.
        if f.is_native {
            continue;
        }
        // A proven `true` carries the rule it was proved under — every return
        // path yields an allocation made on that path — so a transformation
        // that re-routes the returns drops the claim instead of inheriting it.
        // A `false` is the conservative default, which no rule established.
        // Stamped for an owned-object return only: that is the slot codegen
        // marks `noalias`, and the verdict also covers buffers and values
        // whose return slot it does not describe.
        let object_return = matches!(f.return_type, HirType::HeapOwned(_));
        f.returns_fresh_alloc = if object_return && storage.is_fresh_alloc() {
            Stamped::new(
                true,
                PassId::DropInsertion,
                Reason::EveryReturnPathFreshAlloc,
            )
        } else {
            Stamped::conservative(false)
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
        .filter(|(_, def)| matches!(def, HirTypeDef::Struct { .. }))
        .map(|(tid, _)| *tid)
        .collect();
    // The `close` teardown FunctionId of every handle class — read here
    // (a disjoint field from the `&mut program.functions` loop below) so a
    // handle local's scope-exit `CloseStdlibHandle` carries the resolved id.
    let handle_teardowns = &program.stdlib_handle_teardowns;
    let tables = ProgramTables {
        field_plan: &field_plan,
        inlined_ctor_sites: &program.inlined_ctor_sites,
        destructors: &destructors,
        owning_enums: &owning_enums,
        struct_values: &struct_values,
        facts: &facts,
        returns_owned_fresh: &returns_owned_fresh,
        native_fns: &native_fns,
        opaque_returns: &opaque_returns,
        raw_index_fns: &raw_index_fns,
        declared_throws: &declared_throws,
        types: &program.types,
        returns_owned_closure: &returns_owned_closure,
        strings: &strings,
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
    // A site decided with nothing to release carries no entry past the walk.
    unwind_stamps.retain(|_, decs| !decs.is_empty());
    // The same snapshots on the nodes they were keyed by.
    stamp_node_unwind_cleanups(program, &unwind_stamps);
    program.call_site_unwind_cleanups = unwind_stamps;
}

/// Copy each unwind-cleanup snapshot onto the raising node it was keyed by.
///
/// The table is keyed by every throwing *site* — a call, a constructor
/// allocation, an `Await` / `AwaitTimeout` ([`super::walker_ops::collect_throwing_site_ids`])
/// — and each of those node shapes carries the list itself
/// ([`axle_hir_facts::cfg::unwind`]), so a reader consulting the node alone
/// sees exactly what the table holds for it. A node the walk never reaches keeps
/// the unstamped state, which replays nothing: a leak on the throwing path, never
/// a second release of a binding the normal path already dropped.
pub(super) fn stamp_node_unwind_cleanups(
    program: &mut HirProgram,
    stamps: &HashMap<HirNodeId, Vec<HirStmt>>,
) {
    if stamps.is_empty() {
        return;
    }
    let mut w = UnwindStamper { stamps };
    for f in &mut program.functions {
        visitor::walk_hir_block_mut(&mut w, &mut f.body);
    }
}

struct UnwindStamper<'a> {
    stamps: &'a HashMap<HirNodeId, Vec<HirStmt>>,
}

impl HirVisitMut for UnwindStamper<'_> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        if let Some(stmts) = self.stamps.get(&expr.id) {
            unwind::set_node_unwind_cleanups(expr, stmts);
        }
        visitor::walk_hir_expr_mut(self, expr);
    }
}

/// The read-only, program-level lookup tables every per-function rewrite
/// shares: the destructor registry, per-callee parameter ownership +
/// method-dispatch table (move/borrow-aware `moved_out`), and the
/// `returns_owned_fresh` set (`Call`-init owned-object teardown).
#[derive(Clone, Copy)]
pub(super) struct ProgramTables<'a> {
    /// The fields whose displaced values may be released before a store.
    field_plan: &'a FieldPlan,
    /// The allocation sites `ctor_inline` spliced a constructor body at.
    inlined_ctor_sites: &'a HashSet<HirNodeId>,
    destructors: &'a HashSet<TypeId>,
    owning_enums: &'a HashSet<TypeId>,
    /// Every `TypeId` that names a struct — see [`Walker::struct_values`].
    struct_values: &'a HashSet<TypeId>,
    facts: &'a OwnershipFacts,
    returns_owned_fresh: &'a [ReturnedStorage],
    /// `returns_owned_closure[fid.0]` — see [`compute_returns_owned_closure`].
    returns_owned_closure: &'a [Option<ClosureEnvDrop>],
    /// The callees proven to hand back a fresh owned `string` buffer — see
    /// [`Walker::strings`].
    strings: &'a OwnedStringProducers,
    /// `FunctionId.0` of every function with no body in this compilation.
    native_fns: &'a HashSet<u32>,
    /// `FunctionId.0` of every method that answers a handle's registry index
    /// as a bare `i64` — read by [`withheld_by_name`].
    raw_index_fns: &'a HashSet<u32>,
    /// What a call to each function can raise, by `FunctionId.0`
    /// ([`super::unwind_reach::Raised`]).
    declared_throws: &'a [Raised],
    /// The program's type table, for the `base` chain that says which `catch`
    /// clause receives which raised class ([`super::unwind_reach`]).
    types: &'a [(TypeId, HirTypeDef)],
    /// `FunctionId.0` of every stdlib method whose body hands back a receiver
    /// field ([`HirProgram::stdlib_opaque_returns`]).
    opaque_returns: &'a HashSet<u32>,
    /// Per handle-class `TypeId` → its native `close` teardown `FunctionId`
    /// ([`HirProgram::stdlib_handle_teardowns`]). Gates the scope-exit
    /// `CloseStdlibHandle` a handle local receives.
    handle_teardowns: &'a HashMap<TypeId, FunctionId>,
}

pub(super) fn rewrite_function(
    f: &mut HirFunction,
    ids: &mut NodeIdAllocator,
    errors: &mut Vec<SemanticError>,
    tables: ProgramTables,
    unwind_stamps: &mut HashMap<HirNodeId, Vec<HirStmt>>,
) {
    // Before any fact is read off the body: every one of them is asked of a
    // declaration's initialiser, and a `let a : T[];` has none to ask.
    first_store::fold_into_declarations(&mut f.body);
    let local_tys: HashMap<LocalId, HirType> =
        f.locals.iter().map(|l| (l.id, l.ty.clone())).collect();
    let local_nullability: HashMap<LocalId, PointerNullability> =
        f.locals.iter().map(|l| (l.id, l.nullability)).collect();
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
    let rebound_locals = writes::written_locals(&f.body);
    let moved_out = collect_moved_out(
        &f.body,
        tables.facts,
        TeardownFacts {
            destructors: tables.destructors,
            rebound_locals: &rebound_locals,
            handle_classes: tables.handle_teardowns,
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
    let released_by_name = withheld_by_name(f, &moved_out, tables.facts, tables.raw_index_fns);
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
        local_nullability,
        errors,
        fn_span: f.span,
        dtor_elided_containers,
        loop_scope_depth: Vec::new(),
        try_frames: Vec::new(),
        declared_throws: tables.declared_throws,
        types: tables.types,
        decl_scope: HashMap::new(),
        handed_on: HashSet::new(),
        borrow_aliases: borrow_alias::BorrowAliases::default(),
        field_aliases: HashMap::new(),
        field_plan: tables.field_plan,
        field_stores: FieldStoreRule::for_function(f, tables.inlined_ctor_sites),
        handle_teardowns: tables.handle_teardowns,
        destructors: tables.destructors,
        // Locals the body writes after their declaration. A `StackDtor` is
        // registered against a *local*, and codegen runs it over whatever that
        // local holds at scope exit — see `stack_alloc_class_with_dtor`.
        rebound_locals,
        owning_enums: tables.owning_enums,
        struct_values: tables.struct_values,
        sole_use_temps: sole_use_temps::SoleUseTemps::of(f),
        // Seeded past every existing id so a hoisted return temp (the
        // `Return` arm of `handle_stmt`) can't collide with a binding the
        // body already uses.
        minter: LocalMinter::for_function(f),
        releases: withheld_ledger(f, &released_by_name),
        facts: tables.facts,
        returns_owned_fresh: tables.returns_owned_fresh,
        returns_owned_closure: tables.returns_owned_closure,
        strings: tables.strings,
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
    // Retargeted before the splice, so the bindings' own `Param` initialisers
    // stay the one reading of each slot.
    own_params::retarget_written_params(&mut f.body, &entry.retargeted);
    f.body.stmts.splice(0..0, entry.stmts);
    walker.reclaim_retargeted_params(f, &moved_out, &value_dtors, &entry.retargeted);
    walker.rewrite_block(&mut f.body);
    // Register any return-value temps minted during the walk so codegen
    // allocates a slot for them and the later analyses see them.
    walker.minter.commit_to(f);
}
