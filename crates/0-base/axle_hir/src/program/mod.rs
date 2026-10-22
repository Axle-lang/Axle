//! `HirProgram` — the top-level HIR container.
//!
//! Each HIR item is addressed by a typed id so the tree stays flat
//! and cross-references stay `Copy`. The types here hold every kind
//! of declaration Axle supports; AST→HIR construction is a separate
//! phase in `axle_sema`.
//!
//! The container and its own methods live here; the `impl HirProgram`
//! blocks a subject owns live beside it. Its sub-shapes are grouped by the
//! question they answer — `model` (what the program holds), `query` (what is
//! asked of it), `facts` (what an analysis proved about a class), `mint` (the
//! node-id space) — and re-exported here so the historical
//! `use axle_hir::program::HirFunction` paths keep working.

mod analyses_run;
mod error_mask;
mod facts;
mod fingerprint;
#[cfg(debug_assertions)]
mod invariants;
mod mint;
mod model;
mod query;

use std::collections::{HashMap, HashSet};

pub use crate::tables::atomics::{AtomicCell, AtomicLowering, AtomicOperation, AtomicOrdering};
pub use crate::tables::intrinsics::IntrinsicLowering;
pub use analyses_run::AnalysesRun;
pub use error_mask::{ErrorMask, ErrorRanks};
pub use facts::class_facts::ClassFacts;
pub use facts::class_invariant::{HirClassInvariant, HirFieldTerm};
pub use facts::loop_guard::{GuardOperands, HirLoopGuardRanges};
pub use fingerprint::hash_program;
pub use mint::node_id_alloc::NodeIdAllocator;
pub use mint::node_id_uniqueness::duplicate_node_ids;
pub use model::alloc_strategy::{HirAllocStrategy, MallocRuntimeCheck};
pub use model::annotation_value::AnnotationValue;
pub use model::async_drop::{ArrayRelease, AsyncDropKind, AsyncFrameArrayDrop, AsyncFrameDrop};
pub use model::binding::{
    ContainerMove, HirLocal, HirParameter, MapUpsertOps, ParamAbiAttrs, ParamRcConvention,
    SlotClass, UpsertRole,
};
pub use model::dispatch_tables::{
    ImplSelfMethod, TraitBoxRow, TraitDefaultImpl, TraitEdgeArgs, WhenMethod,
};
pub use model::function::{
    FpMode, Heat, HirFunction, HirFunctionKind, HirLambda, InlineHint, InlineRequest, Wait,
};
pub use model::type_def::{
    DeclaredKind, HirConstValue, HirEnumVariant, HirField, HirGlobal, HirTraitMethod, HirTypeDef,
};
pub use query::accessor::HirAccessor;
pub use query::hierarchy::{base_chain_of, base_chain_walk, class_base_of};
pub use query::trait_queries::{class_implements, collect_trait_closure, trait_chain_reaches};

use axle_diagnostics::Span;

use axle_sema_kernel::interval::Interval;
use axle_sema_kernel::relational::Dbc;

use crate::analysis::{PurityInfo, TerminationInfo};
use crate::ids::{FunctionId, GlobalId, HirNodeId, LambdaId, StringId, TypeId};
use crate::stmt::ColdArm;
use crate::ty::LayoutRepr;

/// Top-level HIR container.
///
/// **Write-once contract.** The id-addressed tables are append-only
/// through the `push_*` / `set_*` / `intern_string` helpers, which
/// mint each id from the table's length (`table[id.0].id == id`);
/// `assert_well_formed` re-checks density in debug builds at the end
/// of sema. A direct push silently shifts the id↔slot mapping.
///
/// **Derived tables.** The `HirNodeId`-keyed maps and the analysis sets below
/// are rebuilt by every compilation and never serialised, so a body carried in
/// the stdlib metadata arrives with them empty and the pass that owns each one
/// refills it.
#[derive(Debug, Clone, Default)]
pub struct HirProgram {
    /// Top-level user functions plus stdlib synthesis.
    /// **Invariant**: `functions[fid.0 as usize].id == fid` for
    /// every entry. External callers must use [`Self::push_function`]
    /// to maintain it; pushing onto the field directly would shift
    /// the id↔slot mapping `axle_codegen::hir_codegen::ctx::program_codegen::ProgramCodegen` relies on.
    pub functions: Vec<HirFunction>,
    /// User-defined types (struct / class / trait / enum / alias). Each
    /// entry's `TypeId` is its position in the vec.
    ///
    /// Kept `pub` for the read-side iterations that scan `.types` directly
    /// (LSP, codegen, pretty-print, assignability). Writes route through
    /// [`Self::add_type`] (append) and [`Self::types_def_mut`] (in place — a
    /// stdlib class's method list, an instantiated class's `when` methods, the
    /// class facts analyses stamp).
    pub types: Vec<(TypeId, HirTypeDef)>,
    /// The type slots pass 1 has **reserved** and no lowering has filled in.
    ///
    /// A reservation carries its declared kind and nothing else (see
    /// [`HirTypeDef::reserved`]), so a *kind* question is answerable from it and
    /// a *contents* question is not. This set is what tells the two apart:
    /// [`Self::resolved_def`] refuses a reserved slot, so a rule that reads a
    /// definition's fields, variants, methods or base cannot read emptiness as
    /// an answer. Emptiness is the permissive answer everywhere it is read —
    /// `.iter().all(…)` over nothing is `true` — and for
    /// [`Self::is_inert_value_type`] the permissive answer is a double free.
    ///
    /// Filled by [`Self::reserve_type`] and emptied by [`Self::set_type`], so
    /// membership means exactly "pass 3 has not reached this declaration yet".
    /// Not serialised: the stdlib blob carries only lowered definitions.
    pub reserved_types: HashSet<TypeId>,
    pub lambdas: Vec<HirLambda>,
    /// Top-level `let` / `const` bindings, addressed by [`crate::GlobalId`].
    pub globals: Vec<HirGlobal>,
    /// Interned string literals addressed by `StringId`.
    pub strings: Vec<String>,
    /// Reverse index `string bytes → StringId`, kept in lockstep
    /// with `strings` by `intern_string`. O(1) deduplication.
    /// Not part of any persisted form: `HirProgram` is never
    /// serialised; this index is purely an in-process dedup
    /// accelerator over `strings`.
    string_index: HashMap<String, StringId>,
    /// TypeIds whose LLVM representation is a 32-bit handle (not
    /// a heap struct). Populated by `axle_sema::hir_builder::stdlib_class` when
    /// it synthesises stdlib classes from metadata — the native FFI
    /// side treats each class instance as an `i32` registry index
    /// (`__axle_stdlib_xxx_Foo_new` returns one, `_get/_set/...`
    /// consume one), so the Axle side follows suit.
    ///
    /// Kept `pub` for the read-side `.contains(&ty)` queries
    /// (`axle_codegen::hir_codegen::ctx::program_codegen::ProgramCodegen::is_stdlib_handle`,
    /// `hir_passes::memory::escape::promoter`). Writes funnel through
    /// [`Self::add_stdlib_handle_class`] so external code
    /// can't accidentally smuggle a non-handle TypeId into the
    /// set and break the i32-vs-pointer ABI.
    pub stdlib_handle_classes: HashSet<TypeId>,
    /// Every class `TypeId` synthesised from stdlib metadata (handle,
    /// value, or namespace). Their ctor/method bodies are compiled once
    /// into the embedded `stdlib.bc` with a **frozen** struct layout, so
    /// codegen must reproduce that exact layout in the user unit — a
    /// per-program layout optimisation (dropping a dead RTTI header, say)
    /// would diverge from the baked offsets and misread fields across the
    /// crate boundary. `rtti_layout` reads this to keep every stdlib class's
    /// RTTI header. Populated by `axle_sema::hir_builder::stdlib_class`.
    pub stdlib_classes: HashSet<TypeId>,
    /// Per handle class (a member of [`Self::stdlib_handle_classes`]) →
    /// the [`FunctionId`] of its native `close` teardown, when it declares
    /// one. Populated by `axle_sema::hir_builder::stdlib_class::synthesize`. Read by
    /// `hir_passes::drop_insertion` to stamp a single scope-exit
    /// [`crate::HirStmtKind::CloseStdlibHandle`] on the sole owner of a
    /// handle local. A class absent from this map is torn down by no one
    /// (a leak, never a double-free — the conservative direction, since
    /// `handles::release` double-frees an aliased `i64`). Keyed by the
    /// class TypeId; the resolved `FunctionId` is copied onto the emitted
    /// statement so codegen needs no second lookup.
    pub stdlib_handle_teardowns: HashMap<TypeId, FunctionId>,

    /// Per type → the module that **declares** it (`"std/net"`), for the types
    /// whose declaration site is known.
    ///
    /// The one identity of a type that survives leaving this compilation. A
    /// `TypeId` is minted in registration order within one `HirProgram`, and a
    /// bare name is unique only by coincidence: the stdlib compiles each
    /// `.axle` module to its own bitcode blob and the blobs are merged, so two
    /// modules declaring the same class name hand LLVM one label for two
    /// layouts. Read by codegen when it mints a name into the module
    /// (`hir_codegen::read::class::qualified_name`).
    ///
    /// **Declaring, never compiling.** A class declared in `std/net` and named
    /// from `std/io` is synthesised into the HIR of the module that *uses* it;
    /// keying on the compiling module would give one type two labels, which is
    /// a false disjunction and the worse of the two errors. Every writer takes
    /// the value from the declaration — the metadata's own module for a
    /// synthesised class, the source's module for a declared one, the
    /// template's for an instantiation.
    ///
    /// Absent means "no module identity", and the reader falls back to the
    /// bare name — the behaviour of a single-module compilation, where nothing
    /// can collide.
    pub type_modules: HashMap<TypeId, String>,

    /// Stdlib methods whose result carries **no ownership proof**, whatever
    /// its type: the metadata says the method has an Axle body (not an
    /// `#[axle_native]` shim) that hands back a field of its receiver, and
    /// that body is compiled into `stdlib.bc` / `runtime.bc` rather than
    /// reconstructed here — so this compilation can neither read it nor trust
    /// a shim's malloc contract.
    ///
    /// The signature-only inference elsewhere
    /// (`axle_hir_facts::ownership::strings::native_string_fns`: an `is_native`
    /// function returning `String` hands back a fresh buffer) is right for a
    /// real shim and wrong for such a body.
    /// `Exception::getMessage`'s body is `return self.message`; treating its
    /// result as owned makes the caller free the exception's own field —
    /// **glibc abort**, and only when the result is *bound*, which is why it hid
    /// behind an in-place comparison for so long. The same body shape on any
    /// other single-owner type — a `T[]` field, a handle — is the same abort,
    /// which is why the set is not keyed on the return type.
    ///
    /// Which way this runs: a member of this set is treated as **not** an owned
    /// producer, so an Axle-bodied stdlib method that really does allocate its
    /// result leaks it rather than crashing. Absence keeps today's inference, so
    /// no shim is affected. Populated by
    /// `axle_sema::hir_builder::stdlib_class::native_fn` from
    /// `HirFunctionExport::returns_borrowed_field`.
    pub stdlib_opaque_returns: HashSet<FunctionId>,
    /// Functions a call to which **re-raises an exception its producer
    /// captured** — `Thread.join` waits for the body, then re-stashes onto the
    /// joining thread whatever that body threw.
    ///
    /// The declared `!` set cannot carry it: this raise is *dynamic*, the
    /// joining site cannot name the class the body chose. `may_throw::compute`
    /// seeds from this set the way it seeds from `Await`. A missing entry skips
    /// the post-call poll and loses the exception silently. Populated where the
    /// verb is synthesised (`hir_builder::stdlib_class::native_fn`), never
    /// recovered from a name at read time.
    pub reraises_captured_exception: HashSet<FunctionId>,
    /// TypeIds of the *stdlib-synthesised* exception types (a subset of
    /// all [`HirTypeDef::Exception`] types — user exceptions are excluded).
    /// Throwability itself is the `Exception` variant ([`Self::class_is_throwable`]);
    /// this narrower set marks only the stdlib ones, whose local `TypeId`
    /// differs from the user program's for the same class. Codegen's
    /// `throw` lowering reads it to route a stdlib-exception throw through
    /// the runtime's name→id registry (`axle_native_throw`) instead of the
    /// raw id, so a `catch` matches across the crate boundary. Populated by
    /// `axle_sema::hir_builder::stdlib_class::synthesize`.
    pub stdlib_exception_classes: HashSet<TypeId>,
    /// High-water mark of the program-wide [`HirNodeId`] space. Sema's
    /// `LowerCtx` mints ids during AST→HIR conversion and publishes its mark
    /// here; Phase 2 passes that introduce nodes afterwards (`inline_trivial`
    /// cloning a trivial-fn body into a call site) mint on top of it through
    /// [`Self::alloc_node_id`] / [`Self::take_node_id_allocator`].
    ///
    /// Private, and moved only by that minting API: node-id uniqueness is
    /// what the `HirNodeId`-keyed tables above rest on, so a hand-written
    /// rewind of the counter would re-issue an id already carried by a live
    /// node and silently merge two nodes' stamped facts. Read it with
    /// [`Self::node_id_watermark`], publish a producer's own mark with
    /// [`Self::set_node_id_watermark`].
    node_ids: mint::node_id_alloc::NodeIdWatermark,
    /// Functions whose body **may** propagate an exception to the caller —
    /// through a `throw`, a declared `!` set, or a transitive call to a
    /// function in this set. Populated by
    /// `axle_sema::hir_analyses::may_throw::compute` after the structural
    /// passes run. Its shadow of the same fact is
    /// [`HirFunction::escapes`](crate::HirFunction::escapes), which names the
    /// classes rather than answering yes or no.
    ///
    /// Codegen reads it at the call site, to skip the `axle_has_exception`
    /// poll after a callee proven non-throwing. Functions absent from the set
    /// never throw under any reachable execution.
    ///
    /// Conservatism: native / extern / unresolved targets are members
    /// (they may throw arbitrarily), and a call graph
    /// `may_throw::compute` cannot resolve taints **every** function
    /// rather than none. There is no "did the analysis run" guard on
    /// the read — [`HirProgram::may_throw_for`] is a bare `contains` —
    /// so an empty set answers "nothing throws" and codegen drops the
    /// `axle_has_exception` poll after every call. That is what obliges
    /// the unresolvable-graph path to taint, since it must never leave
    /// the set empty by accident.
    pub may_throw: HashSet<FunctionId>,

    /// Each exception class, densely ranked most-derived-first — the domain an
    /// escaping set is indexed on. Written by
    /// `axle_sema::hir_analyses::error_numbering`.
    pub errors: ErrorRanks,

    /// User functions whose body unconditionally terminates in a
    /// `throw` on every path — error-reporting helpers that never
    /// return normally. Codegen stamps the LLVM `cold` attribute on
    /// these (`functions/declare.rs`) so the optimiser lays their
    /// call sites out of the hot path and weights branches that reach
    /// them as unlikely. Populated by `axle_sema::hir_analyses::cold_fn`;
    /// empty just means "no analysis ran" — `cold` is advisory, so a
    /// miss only costs a layout hint, never correctness.
    pub cold_functions: HashSet<FunctionId>,

    /// Per-`if` "which arm is provably always-cold" hint, keyed by the
    /// `if`'s **condition** node id. An entry is present only for an `if`
    /// whose `then` **or** `else` arm leaves via `throw` (or an
    /// unconditional call to a [`Self::cold_functions`] member) on every
    /// path — never both, never neither. Populated by
    /// `axle_sema::hir_analyses::cold_fn`; codegen's `stmt::if_stmt`
    /// lowering reads it to attach a `!prof` `branch_weights` node steering
    /// the optimiser away from the cold arm. Advisory only (a wrong or
    /// absent value pessimises, never miscompiles); an absent key means the
    /// conservative `ColdArm::Neither` (no weight).
    pub cold_if_arms: HashMap<HirNodeId, ColdArm>,

    /// Conditions of the `if` statements that choose between two cheap scalars
    /// by comparing two loaded values, inside a loop — keyed by the `if`'s
    /// **condition** node id, like [`Self::cold_if_arms`]. Populated by
    /// `axle_sema::hir_analyses::loops::unpredictable_branch`; codegen's
    /// `stmt::if_stmt` lowering reads it to attach LLVM's `!unpredictable` hint,
    /// so the optimiser keeps the choice a conditional move instead of
    /// rebuilding the branch. Advisory only (a wrong stamp costs a conditional
    /// move where a predicted branch was cheaper, never a wrong result); an
    /// absent key means [`crate::stmt::BranchPredictability::Unknown`]. Written
    /// through [`Self::set_unpredictable_branches`].
    pub unpredictable_branches: HashSet<HirNodeId>,

    /// Per-function memory-effect / purity summary, populated by
    /// `axle_sema::hir_analyses::purity`. Drives `memory(...)`,
    /// `nofree`, `nosync` LLVM attributes; an absent key means the
    /// conservative default.
    pub purity: HashMap<FunctionId, PurityInfo>,

    /// Per-function termination summary, populated by
    /// `axle_sema::hir_analyses::termination`. Drives `willreturn` /
    /// `mustprogress`.
    pub termination: HashMap<FunctionId, TerminationInfo>,

    /// `HirNodeId`s of `Call` expressions in tail position. Sema's
    /// `hir_analyses::tail_call::compute` is the sole writer, and
    /// `hir_analyses::call_effects` folds it into each call's own
    /// `tail_position` — which is what codegen reads. A direct read here would
    /// be a second derivation of the same fact.
    pub tail_call_sites: HashSet<HirNodeId>,

    /// The full proven [`Interval`] of every integer expression the `range`
    /// analysis proved `>= 0` — loop-carried LCG values, non-negative-dividend
    /// remainders (`seed % size64`), and `for`-of induction variables — keyed
    /// by `HirNodeId`. Recorded only at the two positions codegen reads: a
    /// `Call` argument (codegen emits `llvm.assume(arg >= lo)`, plus
    /// `llvm.assume(arg <= hi)` when `hi` is a finite bound rather than
    /// [`axle_sema_kernel::interval::POS_INF`], so the inlined accessor's
    /// `index < 0` guard, its upper-bound guard, and its `T | null` collapse)
    /// and a `Div` / `Mod` operand
    /// (codegen picks `urem` / `udiv` when *both* operands are listed — the
    /// signedness choice only needs the entry to exist, not its bounds).
    ///
    /// Two passes write it, each through its own door (CONV-040):
    /// `hir_analyses::range` **replaces** it ([`Self::set_nonneg_values`]) with
    /// the marks its intraprocedural interpretation proves, and
    /// `hir_analyses::nonneg_params` **extends** it
    /// ([`Self::extend_nonneg_values`]) with the interprocedural marks only that
    /// pass can prove — a parameter bounded by its call sites, which the
    /// intraprocedural pass reads as ⊤. The replace is the complete
    /// intraprocedural answer on its own, so the extend must follow it: the
    /// schedule keeps `range` before `nonneg_params`, and swapping the two would
    /// let the replace wipe every interprocedural mark. An empty map (the
    /// default, and what an un-run pass leaves) keeps every guard and the signed
    /// form — correct, just unoptimised. The lattice only ever tightens what is
    /// recorded, never widens a stored bound past what was proven.
    pub nonneg_values: HashMap<HirNodeId, Interval>,

    /// Per `while` guard, the intervals of its two comparison operands — keyed by
    /// the guard expression's `HirNodeId`. What `hir_analyses::short_trip` turns
    /// into a ceiling on the loop's trip count; no other pass reads it.
    ///
    /// Two passes write it, mirroring [`Self::nonneg_values`]:
    /// `hir_analyses::range` **replaces** it ([`Self::set_loop_guard_ranges`])
    /// with its intraprocedural answer, where a parameter reads as ⊤, and
    /// `hir_analyses::nonneg_params` **extends** it
    /// ([`Self::extend_loop_guard_ranges`]) with the re-interpretations under a
    /// parameter seed, which overwrite the entry of a guard they bound tighter.
    /// An absent entry — the default, and what an un-run pass leaves — refines
    /// nothing. Rebuilt every compile; not serialised.
    pub loop_guard_ranges: HashMap<HirNodeId, HirLoopGuardRanges>,

    /// Per function, what its return value is proven to be **given** an interval
    /// its integer parameters stay within — a conditional summary, the condition
    /// being part of it.
    ///
    /// An unconditional interval would say nothing about the shape this exists
    /// for. A mixer `s = (s * 48271) % M` returns a value in `[0, M-1]` when its
    /// seed is in `[0, M-1]`, and **⊤ otherwise**: without an upper bound the
    /// product overflows, and without a lower one the signed `%` takes the
    /// dividend's sign. So the premise travels with the result, the callee is
    /// interpreted under it, and `range` reads the summary only where every
    /// integer argument is proven inside it — the callee assumes, the caller
    /// proves.
    ///
    /// What it unblocks is a **cycle**: `s = mix(s, …)` in a caller's loop feeds
    /// the argument from the callee's own return, so a `Call` read as ⊤ leaves the
    /// caller's local ⊤ from the second iteration on, the join over call sites is
    /// never complete, and the callee's parameter is never seeded at any number of
    /// tours.
    ///
    /// Recursion needs no special case, and a published interval is sound by
    /// construction — `axle_sema::hir_analyses::return_summary` carries the
    /// induction.
    ///
    /// Written by `axle_sema::hir_analyses::nonneg_params`, read by
    /// `hir_analyses::range` at a `Call` node. An absent entry reads as ⊤.
    pub fn_return_bounds: HashMap<FunctionId, HirReturnBound>,

    /// The `HirNodeId` of every call whose **conditional fault** the relational
    /// engine discharged — a callee that faults (throws, returns null, traps)
    /// only when a relational guard holds, at a site where that guard is proven
    /// false.
    ///
    /// `recv.get(i) ?? d` and `recv.set(i, v)` are the instances that pay for
    /// themselves, but the mechanism is not about containers: any function
    /// whose fault is predicated on a difference relation qualifies, and proving
    /// `¬P` at the call kills the box, the poll and the bounds branch together.
    ///
    /// This is the bridge from the *dataflow* proof to `fault_lower`, whose
    /// syntactic dominating-guard walk cannot see a bound established only in
    /// the flow — a loop-carried invariant, a caller precondition. A node in this
    /// set is treated exactly as a dominating guard would be, and the call is
    /// retargeted to the happy path.
    ///
    /// `hir_analyses::relational` is the sole writer; an empty set (the default,
    /// and what an un-run pass leaves) discharges nothing — **fail-closed**, so a
    /// missing entry costs an optimisation and never a bound. Rebuilt every
    /// compile; not serialised (mirrors [`Self::nonneg_values`]).
    pub discharged_faults: HashSet<HirNodeId>,

    /// Per class, the field relations its own methods provably maintain — see
    /// [`HirClassInvariant`]. The field-only projection of the relational
    /// engine's verified invariants; deriving one is the most expensive thing it
    /// does.
    ///
    /// `hir_analyses::relational::invariant` is the sole writer, and it publishes
    /// only what its assume-guarantee fixpoint **verified**: an absent class (the
    /// default, and what an un-run pass leaves) claims nothing, so a missing
    /// entry costs an optimisation and never a bound.
    ///
    /// Its one production reader is the pass-effect fingerprint
    /// ([`hash_program`]) that `axle_sema::pass::watch` hashes per pass to back
    /// the `--emit=decisions` journal's "did this pass change anything". The tier
    /// that *consumes* the invariants to elide an access reads them in the
    /// analysis's own term vocabulary, not this map, so the published projection
    /// is not a second derivation for a consumer — it is what makes the
    /// derivation's result observable to the journal, and dropping it would
    /// report `relational` as inert on every program whose only change is a
    /// published invariant.
    ///
    /// Unlike [`HirFunction::accessor`] it survives monomorphisation — an edge
    /// names field indices, and a generic class's instances share its field
    /// layout.
    pub class_invariants: HashMap<TypeId, Vec<HirClassInvariant>>,

    /// Per call site (`HirNodeId`), what the caller proves about the **actuals**,
    /// expressed over the callee's *formal interface* keys — the caller half of
    /// the interprocedural summary exchange.
    ///
    /// The keys are the callee's canonical interface positions (κ0, each
    /// parameter, its length, its size), so the store is self-describing and
    /// portable between functions: it carries whatever difference relations hold
    /// — `i < recv.length`, `off ≤ M`, `size < recv.size()` — and is never a fact
    /// *about* any one of them. That generality is the point. An earlier
    /// size-specific encoding (a per-argument-pair boolean "is this a size bound
    /// on that receiver") could express one relation between one pair of
    /// container-shaped parameters and nothing else; it was the wrong shape and
    /// is not what this is.
    ///
    /// `hir_analyses::relational` is the sole writer.
    pub call_interface_facts: HashMap<HirNodeId, Dbc>,

    /// For each class `TypeId`, the list of every class whose `base`
    /// chain reaches it (transitively), starting with the parent
    /// itself. Codegen's exception dispatch reads `subclass_closure[Expected]`
    /// instead of recomputing the transitive closure per catch arm.
    /// Sema's `hir_analyses::subclass_closure::run` is the sole writer.
    pub subclass_closure: HashMap<TypeId, Vec<TypeId>>,

    /// Trait dispatch rows, keyed by `(trait, class)`. For a
    /// class that implements `trait`, the entry lists the concrete
    /// `FunctionId` to run for each trait method, indexed in the
    /// same order as `HirTypeDef::Trait.methods`. Codegen selects
    /// the row by the receiver's runtime `__type_id` and indexes it by
    /// the call's `method_index`. Filled by
    /// `hir_analyses::dispatch::trait_dispatch_rows`, the sole writer; every
    /// module declaring a class is in it.
    ///
    /// **Not a vtable**, despite what dispatch through a trait usually means.
    /// Nothing here is emitted: no table of function pointers exists in the
    /// binary, the receiver stays a plain object pointer (no fat pointer, no
    /// ABI change), and codegen resolves the row *at compile time* into a
    /// `switch` over `__type_id` whose arms are **direct** calls. This map is
    /// the compiler's own answer to "which body would each concrete type run",
    /// and it dies with the compilation — which is also what lets an analysis
    /// treat a trait call as a closed set of ordinary call edges
    /// (`hir_analyses::may_throw`) rather than an unresolvable indirect one.
    pub trait_dispatch_rows: HashMap<(TypeId, TypeId), Vec<FunctionId>>,

    /// For each trait `TypeId`, every concrete type whose runtime
    /// `__type_id` implements it (class implementers plus `trait_box_synth`
    /// value boxes), sorted by `TypeId.0`. Codegen's `x is Trait`
    /// membership test reads `trait_impl_closure(trait)` instead of
    /// re-deriving the set from `trait_dispatch_rows` (CONV-001) — the trait-side
    /// mirror of `subclass_closure`. Sole writer: sema's
    /// `hir_analyses::trait_impl_closure`, run after `trait_box_synth`.
    pub trait_impl_closure: HashMap<TypeId, Vec<TypeId>>,

    /// The layout an author *declared*, for the types that declared one.
    ///
    /// The other exclusions the layout passes make ([`Self::stdlib_classes`],
    /// throwables, `async fn` frames) are things the *compiler* knows are
    /// frozen. This one is the author saying so: a type whose fields are read
    /// by code on the other side of the FFI boundary, at offsets that side
    /// computed. Nothing in an Axle declaration can reveal that — the type
    /// looks exactly like any other — so it has to be declared, the way an
    /// `extern "C" fn` declares that its *call* crosses.
    ///
    /// **Absent is the answer for every ordinary type**: no declaration, so the
    /// compiler is free to pack it. One table rather than a set per repr, so a
    /// third arrangement is a variant here and an exhaustive match at every
    /// reader, not a fourth set nobody remembers to consult.
    ///
    /// Read by `hir_analyses::field_layout` (which policy to solve) and
    /// `hir_analyses::field_inline` (no child folded in, on either side of the
    /// field). Populated by `axle_sema::hir_builder::type_def`.
    pub layout_repr: HashMap<TypeId, LayoutRepr>,

    /// Physical slot of each field, by declaration index, for every type whose
    /// fields are laid out in an order other than the one they were written in.
    ///
    /// `field_slots[&ty][logical]` is the position that field occupies in the
    /// emitted struct body. Packing a type by descending alignment removes the
    /// padding declaration order leaves behind — a `{ i8, i64, i8 }` written as
    /// such costs 24 bytes, of which 14 are padding, and 16 when packed.
    ///
    /// A **side table keyed by type, not a field on `HirField`**: the default
    /// — an absent entry — is the identity permutation, so an un-run analysis
    /// lays every type out exactly as it did before. A layout optimisation must degrade to *no*
    /// optimisation, never to a wrong offset.
    ///
    /// A type present here is one sema decided to permute; a type absent from
    /// it is not "unanalysed" but "laid out as declared", and the two are the
    /// same thing to every reader. Sole writer: `hir_analyses::field_layout`;
    /// read only through `ProgramCodegen::phys_field_index`, the single
    /// translation point between a source field index and an LLVM slot.
    pub field_slots: HashMap<TypeId, Vec<u32>>,

    /// Fields whose class-typed child is stored **inside** its parent rather
    /// than behind a pointer to a separate allocation, by declaration index.
    ///
    /// An Axle class is a reference type, so `class Pair { a : Wrap; b : Wrap; }`
    /// is three allocations and two indirections. When the children live and die
    /// with the parent — what an `own` field means — one allocation and a fixed
    /// offset do instead.
    ///
    /// Absent *is* the pointer field, the same discipline as
    /// [`Self::field_slots`]: a field this does not name is laid out as it
    /// always was. Sole writer: `hir_analyses::field_inline`, whose gate is
    /// stated as a list of reasons to refuse — a field left alone costs an
    /// allocation, a field wrongly inlined is a dangling pointer.
    pub inline_fields: HashMap<TypeId, HashSet<u32>>,

    /// For each class `TypeId`, whether a fresh allocation of it needs
    /// a pre-ctor `memset(self, 0)`. `true` (the conservative value,
    /// also returned for any absent key) when the type has no
    /// registered ctor or its ctor does not provably initialise every
    /// field (`!ctor_inits_all`); `false` when the ctor writes every
    /// field on the straight-line path. Codegen's `alloc/heap.rs`
    /// reads this by `TypeId` at every `new T(args)` site — both the
    /// `*Alloc` HIR nodes and the bare-`Foo(args)` constructor-call
    /// path — instead of re-combining the `constructors` index with
    /// `ctor_inits_all`. Sema's `hir_analyses::zero_init::run` is the sole
    /// writer; it must run after `ctor_init` (it reads `ctor_inits_all`).
    pub requires_zero_init: HashMap<TypeId, bool>,

    /// `true` when at least one `HirCallTarget::VectorBuiltin` exists
    /// in the program — i.e. the user code actually invokes a SIMD
    /// op via the surface syntax (`f32x8.splat(...)` etc.).
    ///
    /// Codegen's `main_prologue::emit_simd_init` consults this flag
    /// and skips the `__axle_simd_init` call entirely for programs
    /// that never touch SIMD, sparing them the start-up `cpuid` and atomic
    /// stores.
    ///
    /// Set by sema's `vector_builtins::make_vec_call` (each call-site
    /// flips the flag once); never reset.
    pub uses_simd: bool,

    /// `true` iff a `hash_key` builtin call survives anywhere in the
    /// final HIR — the exact condition under which codegen's builtin
    /// dispatcher emits a load of `@axle_hash_seed_lo` / `_hi`.
    ///
    /// Codegen's `builtins::emit_hash_seed_init` consults this flag and
    /// skips the `__axle_stdlib_random_nextI64` prologue + global write
    /// for programs that never hash, saving one runtime FFI hop at
    /// startup on the (large) population of binaries that never touch a
    /// `HashMap` / `HashSet` / `hash_key` call.
    ///
    /// Sole writer: sema's `hir_analyses::hash_key_usage`, a whole-program
    /// scan that runs last. It is a scan and not a lowering-time flip
    /// because a `hash_key` call also enters the program through generic
    /// instantiation of a stdlib container template, whose body is cloned
    /// from `stdlib_meta.bin` and never crosses the AST lowerer — a door
    /// no lowering-site flip can see. An unset flag on a program that
    /// hashes leaves both globals stored-nowhere: every hash keys against
    /// zero and the advertised HashDoS resistance is absent.
    pub uses_hash_key: bool,

    /// Whether any function of the final HIR allocates in the arena or
    /// registers an arena finalizer — the binary-wide fact that decides
    /// whether the program entry hands the runtime the operations that move
    /// the arena globals with the running context.
    ///
    /// Sole writer: sema's `hir_analyses::arena_usage`, in the walk that stamps
    /// each function's `uses_arena`, so the two answers cannot disagree. A
    /// wrong `false` silently loses a parked context's arena; a wrong `true`
    /// costs four small bodies and one call.
    pub uses_arena: bool,

    /// Set by sema whenever a `throw` / `try` / `catch` block is built.
    /// Codegen's `main_prologue::emit_class_registry` skips the
    /// exception-class table for programs with no user-level exception
    /// handling. An uncaught native
    /// throw still aborts cleanly via `axle_unhandled_exception` — the
    /// registry is only consulted by `axle_native_throw` when a catch site
    /// needs the class id, and without any `catch` it is dead weight.
    pub uses_exceptions: bool,

    /// `true` once `realloc_idiom` has stamped at least one
    /// [`HirMallocArray::supersedes`] — an allocation that grows a buffer and
    /// rewrites its `[ capacity | length ]` header in place.
    ///
    /// Read by codegen to decide whether a dynamic array's length load may
    /// carry `!invariant.load`. That metadata says the word never changes at
    /// that address; a grow rewrites exactly that word, so asserting it in a
    /// program that grows lets LLVM answer a post-grow bounds guard from a
    /// pre-grow load. Which way the default runs: `false` is the *permissive*
    /// answer here, so the flag must be set by the pass that creates the
    /// hazard, never inferred by the consumer.
    pub has_buffer_realloc: bool,

    /// `true` when the whole program provably creates **no** `Weak<T>` — no
    /// `HirExprKind::Downgrade` node and no `HeapWeak` type anywhere (and the
    /// stdlib is itself `Weak`-free, so nothing downgrades behind the FFI).
    /// Every shared object's weak count is then invariably `1`, so codegen's
    /// last-strong drop releases the block through `axle_shared_dealloc`
    /// (a bare `dealloc`) instead of `axle_shared_free` (an atomic weak
    /// decrement + `Acquire` fence). The **safe default is `false`** — an
    /// un-run analysis keeps the full weak-aware free. Sole writer: sema's
    /// `hir_analyses::shared_weak_usage`.
    pub program_weak_free: bool,

    /// `true` while compiling the stdlib itself into the embedded
    /// `stdlib.bc` (the module carries the `is_stdlib_module` flag). The
    /// stdlib's class layouts are frozen by this build and reproduced by
    /// every user compilation, so a per-program layout optimisation
    /// (`rtti_layout`) must be a no-op here — otherwise `stdlib.bc` and the
    /// user unit would disagree on a shared class's field offsets.
    pub is_stdlib_build: bool,

    /// The native libraries the link line owes this program: each library an
    /// `extern "C" from "lib" { … }` block named, for the declarations that
    /// survived `@target` selection, deduplicated, in first-occurrence order.
    ///
    /// A fact of the *selected* AST: a block selected away takes its library
    /// with it, and an empty block links nothing. Written once, through
    /// [`Self::set_link_libs`], by the `axle_sema` entry point after the pass
    /// schedule; the driver reads it and derives nothing.
    pub link_libs: Vec<String>,

    /// Trait `impl Self` method bodies lowered to free functions, one per
    /// branch of a single-method trait. Method-call resolution reads it to
    /// dispatch a trait method statically on a concrete (notably primitive)
    /// receiver, which has no RTTI header for the trait-switch path.
    pub impl_self_methods: Vec<ImplSelfMethod>,

    /// Trait default method bodies grafted onto an implementing class that
    /// omitted the method. Each entry's `function` is a free `HirFunction`
    /// (leading param `self : HeapOwned<User(class)>`, body = the lowered
    /// `default_body`); method-call resolution reads it as a fallback when a
    /// class declares no method of that name.
    pub trait_default_impls: Vec<TraitDefaultImpl>,

    /// The type arguments each class states for a trait it lists
    /// (`class Counter : Iterator<i32>`), one row per listed trait.
    /// Read through [`Self::edge_args_of`], which resolves an inherited edge
    /// along the base chain; written through [`Self::record_trait_edge_args`]
    /// by the lowering of the class's `:` clause and by generic instantiation.
    /// Trait conformance binds the contract's `TypeParam`s with it.
    pub trait_edge_args: Vec<TraitEdgeArgs>,

    /// `when T : Bound { … }` conditional-method templates (one per gated
    /// method on a generic class). Each carries the `TypeParam`-typed template
    /// `function` plus the gate (`param_idx`, `bound_trait_ids`);
    /// `stdlib_class::instantiate` clones the method into a `Class<Arg>`
    /// instance only when `Arg` satisfies every bound (else a call is `E0015`).
    pub class_when_methods: Vec<WhenMethod>,

    /// Primitive→trait coercion boxes; `trait_box_synth`
    /// materialises one `trait_dispatch_rows` row per entry. See [`TraitBoxRow`].
    pub trait_box_rows: Vec<TraitBoxRow>,

    /// FunctionIds whose LLVM function is referenced **other than as the
    /// callee of a direct call** — held in a `trait_dispatch_rows` dispatch row,
    /// captured by a `spawn` thunk, or registered as an `async` coroutine
    /// resume with the runtime. Such a function is reached through a path
    /// codegen emits with the C calling convention (a dispatch-row/`spawn`/
    /// runtime edge), so its declaration must keep `ccc`.
    ///
    /// Codegen's calling-convention policy reads this set: an `Internal`,
    /// non-address-taken **free** function is stamped `fastcc` on its
    /// definition AND every direct call site, symmetrically (a decl↔call
    /// convention mismatch is UB). A function in this set is excluded, so
    /// it stays `ccc` on both sides. Populated by
    /// `axle_sema::hir_analyses::address_taken`; an empty set (an un-run
    /// pass) keeps every function `ccc` — correct, just unoptimised.
    pub address_taken: HashSet<FunctionId>,

    /// Per-analysis "has-run" flags. `assert_well_formed` consults
    /// this in debug builds to flag a HirProgram reaching codegen
    /// without every required sema analysis having executed —
    /// without the bitmask we could not catch the case (every
    /// stamped enum has a valid default that doubles as a sentinel,
    /// so a missing analysis silently lets codegen consume the
    /// conservative-but-wrong default).
    pub analyses_run: AnalysesRun,

    /// `(class TypeId, field index)` of every generic-collection instance
    /// whose backing array holds **owned** `string` elements — the template
    /// field was a dynamic array of a type parameter (`T[]`) monomorphised
    /// to `string[]` (e.g. `HashMap<string, _>.keys`,
    /// `ArrayList<string>.data`). Stamped per instantiation by
    /// `axle_sema::hir_builder::stdlib_class::instantiate` (sibling to the
    /// element-store-inc pass); read by `synth_dtor` to classify that field
    /// as [`crate::ArrayElementCleanup::FreeString`] so the instance's
    /// synthesised destructor frees each live slot.
    ///
    /// Bounds the string-teardown blast radius to instantiated collections:
    /// a plain user `string[]` field (not from a type parameter) is never
    /// stamped, so its possibly-aliased elements are left alone. Populated
    /// during AST→HIR and consumed by the later `synth_dtor` pass within the
    /// same compilation; `HirProgram` is never serialised, so no persisted
    /// form carries it.
    pub owned_string_array_fields: HashSet<(TypeId, u32)>,

    /// Class `TypeId`s whose `Shared<T>` handle is **proven** to never
    /// cross a `spawn` boundary — the handle is never captured into a
    /// `spawn` argument or a `spawn` callee's retained parameter/return,
    /// never handed to a body-less `extern "C"` function (the FFI thread
    /// channel), and unreachable from any class a `spawn` DOES touch
    /// through the field graph. Per-**class**, not per-allocation: two
    /// aliases of the same class resolve the same fact, so aliasing /
    /// reassignment can never inc atomically at one site and
    /// non-atomically at another.
    ///
    /// This is the raw per-class fact; the primary consumer is
    /// [`crate::RefcountAtomicity`], **stamped directly onto** every
    /// `RefcountInc` / `RefcountDec` node and `ArrayElementCleanup::RefcountDec`
    /// slot cleanup from this same set (CONV-001: codegen's hot refcount
    /// emitters read that stamped field, no table lookup). This set stays
    /// on the program only for the handful of codegen sites with **no**
    /// HIR refcount node to stamp — a bare-pointer inc/dec on a value
    /// already in hand (a closure capture, an env-drop,
    /// `Shared::try_unwrap`) — via `ProgramCodegen::refcount_atomicity`.
    /// Empty (the default) keeps every class on the atomic path, so an
    /// un-run pass — or a class this analysis cannot prove confined — is
    /// always correct, merely unoptimised. Populated by
    /// `axle_sema::hir_analyses::thread_locality`.
    pub thread_local_shared_classes: HashSet<TypeId>,
}

impl HirProgram {
    pub fn new() -> Self {
        Self::default()
    }

    /// Add a function and return its [`FunctionId`].
    ///
    /// The id is the table length at the push, so an append never moves an
    /// id already handed out: this is what lets a pass run after the name
    /// tables freeze (`synth_dtor`, `async_lowering`) and still push. The
    /// three `push_*` are the only **appenders** of `functions` / `types` /
    /// `globals` outside this crate — `set_function` and `set_type` fill a
    /// slot one of them already reserved, which moves nothing.
    /// `check_program_tables_pushed_through_one_door.sh` holds every
    /// length-changing or order-changing call on the field to that, because a
    /// caller that computed its own id — or reordered the table under one
    /// already handed out — is the write that shifts a slot every consumer
    /// has indexed.
    pub fn push_function(&mut self, mut f: HirFunction) -> FunctionId {
        let id = FunctionId::new(self.functions.len() as u32);
        f.id = id;
        self.functions.push(f);
        id
    }

    /// Iterate user-defined (non-native) functions by shared borrow.
    /// Every sema analysis/check that skips `is_native` fns can drop
    /// its `for f in &program.functions { if f.is_native { continue } }`
    /// boilerplate and use this filter directly.
    pub fn iter_user_functions(&self) -> impl Iterator<Item = &HirFunction> {
        self.functions.iter().filter(|f| !f.is_native)
    }

    /// Mutable counterpart of [`Self::iter_user_functions`] — same
    /// `is_native` skip semantics.
    pub fn iter_user_functions_mut(&mut self) -> impl Iterator<Item = &mut HirFunction> {
        self.functions.iter_mut().filter(|f| !f.is_native)
    }

    /// Iterate the functions [`HirFunction::is_rewritable_body`] admits, for a
    /// pass that rewrites every one of them or stamps a fact about each.
    pub fn iter_rewritable_functions_mut(&mut self) -> impl Iterator<Item = &mut HirFunction> {
        self.functions.iter_mut().filter(|f| f.is_rewritable_body())
    }

    /// Iterate the functions [`HirFunction::is_source_body`] admits, for an
    /// analysis that reads each body as the source's control flow.
    pub fn iter_source_functions(&self) -> impl Iterator<Item = &HirFunction> {
        self.functions.iter().filter(|f| f.is_source_body())
    }

    /// Mutable counterpart of [`Self::iter_source_functions`].
    pub fn iter_source_functions_mut(&mut self) -> impl Iterator<Item = &mut HirFunction> {
        self.functions.iter_mut().filter(|f| f.is_source_body())
    }

    /// Overwrite the function at `id` with `hf`, preserving the id.
    /// Used by the `lower_decls::LowerDeclarationsVisitor` to fill in the body
    /// of a function whose slot was pre-reserved by
    /// `RegisterVisitor`. Panics on out-of-range indices — ids are
    /// always obtained from a prior `push_function`, so that's a
    /// programming error.
    pub fn set_function(&mut self, id: FunctionId, mut hf: HirFunction) {
        hf.id = id;
        *self
            .functions
            .get_mut(id.0 as usize)
            .expect("set_function id must address a slot pre-reserved by push_function") = hf;
    }

    /// Add a type definition and return its [`TypeId`]. Append-only for the
    /// same reason as [`Self::push_function`]: the id is the table length,
    /// minted here and nowhere else.
    pub fn push_type(&mut self, def: HirTypeDef) -> TypeId {
        let id = TypeId::new(self.types.len() as u32);
        self.types.push((id, def));
        id
    }

    /// Record the type arguments a class states for a generic trait it lists.
    ///
    /// The one door for [`Self::trait_edge_args`] rows: the lowering of a class's
    /// `:` clause writes the rows, and generic instantiation copies a
    /// template's rows onto each instance with the arguments substituted.
    pub fn record_trait_edge_args(&mut self, edge: TraitEdgeArgs) {
        self.trait_edge_args.push(edge);
    }

    /// Reserve a slot for a declaration of `kind`, to be filled by
    /// [`Self::set_type`] when pass 3 reaches it.
    ///
    /// The one door for a reservation, so "is this slot still a reservation"
    /// has one writer and cannot drift from the slot's contents.
    pub fn reserve_type(&mut self, kind: DeclaredKind, name: &str, span: Span) -> TypeId {
        let id = self.push_type(HirTypeDef::reserved(kind, name, span));
        self.reserved_types.insert(id);
        id
    }

    /// The definition at `id`, or `None` while the slot is still the
    /// reservation pass 1 made.
    ///
    /// **Read this, not `types[id]`, for anything that inspects a definition's
    /// contents** — its fields, variants, methods, base or implemented traits.
    /// A reservation has none of those yet, and every predicate that folds over
    /// them answers the permissive way on an empty collection. The `None` is
    /// the caller's cue to give the conservative answer instead of a vacuous
    /// one; a *kind* question needs no such care, because a reservation carries
    /// its kind.
    pub fn resolved_def(&self, id: TypeId) -> Option<&HirTypeDef> {
        if self.reserved_types.contains(&id) {
            return None;
        }
        self.types.get(id.0 as usize).map(|(_, def)| def)
    }

    /// Overwrite the type definition at `id`, preserving the id — the
    /// type counterpart of [`Self::set_function`]. Pairs with the
    /// placeholder slot `RegisterVisitor` reserves so a type synthesised
    /// mid-lowering can't take a not-yet-committed id. Panics out of range.
    ///
    /// This is what ends a reservation: after it, [`Self::resolved_def`] hands
    /// the definition out.
    pub fn set_type(&mut self, id: TypeId, def: HirTypeDef) {
        *self
            .types
            .get_mut(id.0 as usize)
            .expect("set_type id must address a slot pre-reserved by push_type") = (id, def);
        self.reserved_types.remove(&id);
    }

    /// Add a type definition and return its [`TypeId`]. Alias for
    /// [`Self::push_type`], under the `add_*` spelling the API surface
    /// uses for invariant-maintaining mutators.
    pub fn add_type(&mut self, def: HirTypeDef) -> TypeId {
        self.push_type(def)
    }

    /// In-place mutator for an already-registered type definition.
    /// Stdlib class synthesis (`axle_sema::hir_builder::stdlib_class`)
    /// allocates a class TypeId before knowing its method list, then
    /// patches the methods in once they are synthesised. Returns
    /// `None` for an out-of-range id so the caller can produce a
    /// diagnostic rather than panic.
    pub fn types_def_mut(&mut self, id: TypeId) -> Option<&mut HirTypeDef> {
        self.types.get_mut(id.0 as usize).map(|(_, d)| d)
    }

    /// Record that `id` is declared by `module` — see [`Self::type_modules`]
    /// for why the *declaring* module is the only value that may be passed.
    pub fn set_type_module(&mut self, id: TypeId, module: impl Into<String>) {
        self.type_modules.insert(id, module.into());
    }

    /// The module that declares `id`, or `None` when the declaration site is
    /// unknown — in which case the type's identity outside this compilation is
    /// its bare name.
    pub fn type_module(&self, id: TypeId) -> Option<&str> {
        self.type_modules.get(&id).map(String::as_str)
    }

    /// Mark `id` as a stdlib-handle class. Invariant guard:
    /// only `axle_sema::hir_builder::stdlib_class` should call this — every
    /// codegen path that decides between the `i64`-handle ABI and heap
    /// pointer ABI consults [`Self::stdlib_handle_classes`] as
    /// the source of truth.
    pub fn add_stdlib_handle_class(&mut self, id: TypeId) {
        self.stdlib_handle_classes.insert(id);
    }

    /// Stamp [`Self::uses_arena`] — the fact's one write door, called by
    /// `hir_analyses::arena_usage` alone.
    pub fn set_uses_arena(&mut self, uses_arena: bool) {
        self.uses_arena = uses_arena;
    }

    /// Publish [`Self::link_libs`] — the fact's one write door, called by the
    /// `axle_sema` entry point once the pass schedule has run, so no pass reads
    /// a half-written list.
    pub fn set_link_libs(&mut self, link_libs: Vec<String>) {
        self.link_libs = link_libs;
    }

    /// Publish [`Self::discharged_faults`] — the fact's one write door (CONV-040).
    /// `hir_analyses::relational` is the single pass that concludes it, from the
    /// whole-program solve's `¬P` discharges.
    pub fn set_discharged_faults(&mut self, discharged_faults: HashSet<HirNodeId>) {
        self.discharged_faults = discharged_faults;
    }

    /// Replace [`Self::nonneg_values`] with `range`'s intraprocedural marks — one
    /// of the fact's two write doors (CONV-040), called by
    /// `hir_analyses::range` alone.
    ///
    /// A replace, not a merge: `range` re-interprets every body from scratch, so
    /// its map is the whole intraprocedural answer and must clear any earlier
    /// round's. `hir_analyses::nonneg_params` then extends the result, and the
    /// schedule keeps `range` before it so the extend lands on a complete base.
    pub fn set_nonneg_values(&mut self, nonneg_values: HashMap<HirNodeId, Interval>) {
        self.nonneg_values = nonneg_values;
    }

    /// Add `hir_analyses::nonneg_params`'s interprocedural marks to
    /// [`Self::nonneg_values`] — the fact's other write door (CONV-040), called
    /// by that pass alone.
    ///
    /// An extend, not a replace: the pass runs after `range` and proves marks
    /// `range` could not (a parameter its visible call sites bound), so a replace
    /// here would wipe every intraprocedural mark. Growth is monotone — a mark is
    /// added only on proof — so a later tour unions into what an earlier one left
    /// and never weakens it.
    pub fn extend_nonneg_values(&mut self, marks: HashMap<HirNodeId, Interval>) {
        self.nonneg_values.extend(marks);
    }

    /// Replace [`Self::loop_guard_ranges`] with `range`'s intraprocedural answer —
    /// one of the fact's two write doors (CONV-040), called by
    /// `hir_analyses::range` alone. A replace for the reason
    /// [`Self::set_nonneg_values`] is one.
    pub fn set_loop_guard_ranges(&mut self, ranges: HashMap<HirNodeId, HirLoopGuardRanges>) {
        self.loop_guard_ranges = ranges;
    }

    /// Add the guard ranges a parameter-seeded re-interpretation proved to
    /// [`Self::loop_guard_ranges`] — the fact's other write door (CONV-040),
    /// called by `hir_analyses::nonneg_params` alone.
    ///
    /// An entry replaces the one for the same guard: a seeded run answers for the
    /// same loop under a premise every visible call site proves, so its ranges
    /// are the tighter and equally sound reading of that guard.
    pub fn extend_loop_guard_ranges(&mut self, ranges: HashMap<HirNodeId, HirLoopGuardRanges>) {
        self.loop_guard_ranges.extend(ranges);
    }

    /// Publish [`Self::may_throw`] — the fact's one write door (CONV-040).
    /// `hir_analyses::may_throw` is the single pass that concludes it.
    pub fn set_may_throw_table(&mut self, may_throw: HashSet<FunctionId>) {
        self.may_throw = may_throw;
    }

    /// Publish [`Self::tail_call_sites`] — the fact's one write door (CONV-040).
    /// `hir_analyses::tail_call` is the single pass that concludes it.
    pub fn set_tail_call_sites(&mut self, tail_call_sites: HashSet<HirNodeId>) {
        self.tail_call_sites = tail_call_sites;
    }

    /// Record that the escape stamp ran, the proof `drop_insertion` asserts
    /// before it decides who owes a release.
    pub fn record_escape_analysis_ran(&mut self) {
        self.analyses_run.escape_analysis = true;
    }

    /// Publish [`Self::class_invariants`] — the fact's one write door (CONV-040).
    /// `hir_analyses::relational` is the single pass that concludes it, from the
    /// assume-guarantee fixpoint it verified.
    pub fn set_class_invariants(
        &mut self,
        class_invariants: HashMap<TypeId, Vec<HirClassInvariant>>,
    ) {
        self.class_invariants = class_invariants;
    }

    /// Publish [`Self::call_interface_facts`] — the fact's one write door
    /// (CONV-040). `hir_analyses::relational` is the single pass that concludes
    /// it, from what each caller proves about its actuals.
    pub fn set_call_interface_facts(&mut self, call_interface_facts: HashMap<HirNodeId, Dbc>) {
        self.call_interface_facts = call_interface_facts;
    }

    /// Register `close_fid` as the native-`close` teardown of handle class
    /// `id`. Only `axle_sema::hir_builder::stdlib_class::synthesize` should call this,
    /// paired with [`Self::add_stdlib_handle_class`]. Absence means the
    /// class is never auto-closed at scope exit.
    pub fn add_stdlib_handle_teardown(&mut self, id: TypeId, close_fid: FunctionId) {
        self.stdlib_handle_teardowns.insert(id, close_fid);
    }

    /// The native `close` teardown [`FunctionId`] of handle class `id`, or
    /// `None` when the class declares no teardown. Read by codegen's
    /// [`crate::HirStmtKind::CloseStdlibHandle`] lowering.
    pub fn stdlib_handle_teardown(&self, id: TypeId) -> Option<FunctionId> {
        self.stdlib_handle_teardowns.get(&id).copied()
    }

    /// Mark `id` as a stdlib-synthesised throwable class.
    /// Only `axle_sema::hir_builder::stdlib_class::synthesize` should call this —
    /// see [`Self::stdlib_exception_classes`] for the rationale.
    pub fn add_stdlib_exception_class(&mut self, id: TypeId) {
        self.stdlib_exception_classes.insert(id);
    }

    /// Add a lambda body and return its [`LambdaId`].
    pub fn push_lambda(&mut self, mut l: HirLambda) -> LambdaId {
        let id = LambdaId::new(self.lambdas.len() as u32);
        l.id = id;
        self.lambdas.push(l);
        id
    }

    /// Add a top-level global and return its [`GlobalId`] — append-only for
    /// the same reason as [`Self::push_function`]. The incoming `g.id` is
    /// overwritten.
    pub fn push_global(&mut self, mut g: HirGlobal) -> GlobalId {
        let id = GlobalId::new(self.globals.len() as u32);
        g.id = id;
        self.globals.push(g);
        id
    }

    /// Intern a string literal and return its [`StringId`]. If the
    /// same bytes were already interned, return the existing id —
    /// O(1) amortised via `string_index`.
    pub fn intern_string(&mut self, s: String) -> StringId {
        if let Some(&id) = self.string_index.get(&s) {
            return id;
        }
        let id = StringId::new(self.strings.len() as u32);
        self.string_index.insert(s.clone(), id);
        self.strings.push(s);
        id
    }

    // Read-side accessors live in [`query`], node-id minting in
    // [`mint::node_id_alloc`], the uniqueness audit in
    // [`mint::node_id_uniqueness`], debug-only invariants in [`invariants`].
}

/// One function's conditional return summary: what it returns, and the premise
/// that makes the answer true.
///
/// The premise applies to **every** integer parameter rather than one per
/// position: the shapes this serves carry a single value of interest (a seed, an
/// accumulator), and per-parameter premises would have to be matched positionally
/// at the call site — one more thing to get wrong, for no measured gain.
///
/// Both halves are needed to use it. A result without its premise is a claim about
/// nothing, and `range` refuses the summary unless every integer argument it can
/// see sits inside `premise`.
#[derive(Clone, Copy, Debug)]
pub struct HirReturnBound {
    /// The interval every integer parameter must be proven within.
    pub premise: Interval,
    /// What the return value is then proven within.
    pub result: Interval,
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;

    use super::*;
    use crate::stmt::HirBlock;
    use crate::ty::HirType;

    #[test]
    fn empty_program_construction() {
        let p = HirProgram::new();
        assert!(p.functions.is_empty());
        assert!(p.types.is_empty());
        assert!(p.lambdas.is_empty());
    }

    #[test]
    fn push_function_assigns_id() {
        let mut p = HirProgram::new();
        let f = HirFunction {
            id: FunctionId::new(999), // will be overwritten
            name: "main".into(),
            body: HirBlock::empty(Span::dummy()),
            ..Default::default()
        };
        let id = p.push_function(f);
        assert_eq!(id, FunctionId::new(0));
        assert_eq!(p.function(id).name, "main");
    }

    #[test]
    fn intern_string_dedupes() {
        let mut p = HirProgram::new();
        let a = p.intern_string("hello".into());
        let b = p.intern_string("hello".into());
        let c = p.intern_string("world".into());
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert_eq!(p.string(a), "hello");
        assert_eq!(p.string(c), "world");
    }

    /// The three tables mint ids from their own length, independently of
    /// one another and of anything pushed before — an append after other
    /// appends lands one past the last id, never on a slot already handed
    /// out. This is the whole write-once contract the vectors carry: they
    /// are append-only, not frozen.
    #[test]
    fn test_push_ids_are_the_table_length_at_push() {
        let mut p = HirProgram::new();
        let f = |name: &str| HirFunction {
            name: name.into(),
            body: HirBlock::empty(Span::dummy()),
            ..Default::default()
        };
        let alias = |name: &str| HirTypeDef::Alias {
            name: name.into(),
            target: HirType::I32,
            span: Span::dummy(),
        };
        let g = |name: &str| HirGlobal {
            id: GlobalId::new(999),
            name: name.into(),
            ty: HirType::I32,
            init: HirConstValue::Int(0),
            span: Span::dummy(),
        };
        assert_eq!(p.push_function(f("a")), FunctionId::new(0));
        assert_eq!(p.push_type(alias("A")), TypeId::new(0));
        assert_eq!(p.push_global(g("G")), GlobalId::new(0));
        assert_eq!(p.push_function(f("b")), FunctionId::new(1));
        assert_eq!(p.push_function(f("c")), FunctionId::new(2));
        assert_eq!(p.push_type(alias("B")), TypeId::new(1));
        let gid = p.push_global(g("H"));
        assert_eq!(gid, GlobalId::new(1));
        assert_eq!(p.globals[gid.0 as usize].id, gid);
        assert_eq!(p.function(FunctionId::new(2)).name, "c");
    }

    #[test]
    fn push_type_assigns_id() {
        let mut p = HirProgram::new();
        let id = p.push_type(HirTypeDef::Alias {
            name: "Int".into(),
            target: HirType::I32,
            span: Span::dummy(),
        });
        assert_eq!(id, TypeId::new(0));
        assert!(matches!(p.type_def(id), HirTypeDef::Alias { .. }));
    }
}
