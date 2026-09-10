//! `HirProgram` — the top-level HIR container.
//!
//! Each HIR item is addressed by a typed id so the tree stays flat
//! and cross-references stay `Copy`. The types here hold every kind
//! of declaration Axle supports; AST→HIR construction is a separate
//! phase in `axle_sema`.
//!
//! The container itself + every `impl HirProgram` method live in
//! this file. Sub-shapes — parameter / local bindings, function /
//! lambda shapes, type definitions — live in sibling modules and are
//! re-exported here so the historical
//! `use axle_hir::program::HirFunction` paths keep working.

mod accessor;
mod alloc_strategy;
mod analyses_run;
mod binding;
mod binding_queries;
mod call_resolve;
mod class_facts;
mod class_invariant;
mod class_queries;
mod destructors;
mod dispatch_tables;
mod fingerprint;
mod function;
mod hierarchy;
#[cfg(debug_assertions)]
mod invariants;
mod node_id_alloc;
mod node_id_uniqueness;
mod queries;
mod type_def;
mod value_type;

pub use accessor::HirAccessor;
pub use alloc_strategy::{HirAllocStrategy, MallocRuntimeCheck};
pub use analyses_run::AnalysesRun;
pub use binding::{
    ContainerMove, HirLocal, HirParameter, MapUpsertOps, ParamAbiAttrs, ParamRcConvention,
    SlotClass, UpsertRole,
};
pub use class_facts::ClassFacts;
pub use class_invariant::{HirClassInvariant, HirFieldTerm};
pub use dispatch_tables::{ImplSelfMethod, TraitBoxRow, TraitDefaultImpl, WhenMethod};
pub use fingerprint::hash_program;
pub use function::{
    FpMode, HirFunction, HirFunctionKind, HirLambda, InlineHint, IntrinsicLowering,
};
pub use hierarchy::{base_chain_of, base_chain_walk, class_base_of};
pub use node_id_alloc::NodeIdAllocator;
pub use node_id_uniqueness::duplicate_node_ids;
pub use queries::{class_implements, collect_trait_closure, trait_chain_reaches};
pub use type_def::{
    DeclaredKind, HirConstValue, HirEnumVariant, HirField, HirGlobal, HirTraitMethod, HirTypeDef,
};

use axle_diagnostics::Span;
use axle_sema_kernel::interval::Interval;
use axle_sema_kernel::relational::Dbc;

use crate::analysis::{PurityInfo, TerminationInfo};
use crate::ids::{FunctionId, HirNodeId, LambdaId, StringId, TypeId};
use crate::ty::LayoutRepr;

/// Top-level HIR container. Every item is addressed by id;
/// references are Copy-cheap indices.
///
/// **Write-once contract.** The id-addressed tables are append-only
/// through the `push_*` / `set_*` / `intern_string` helpers, which
/// mint each id from the table's length (`table[id.0].id == id`);
/// `assert_well_formed` re-checks density in debug builds at the end
/// of sema. A direct push silently shifts the id↔slot mapping.
#[derive(Debug, Clone, Default)]
pub struct HirProgram {
    /// Top-level user functions plus stdlib synthesis.
    /// **Invariant**: `functions[fid.0 as usize].id == fid` for
    /// every entry. External callers must use [`Self::push_function`]
    /// to maintain it; pushing onto the field directly would shift
    /// the id↔slot mapping `axle_codegen::ProgramCodegen` relies on.
    pub functions: Vec<HirFunction>,
    /// User-defined types (struct / class / trait / enum /
    /// alias). **Invariant**: each entry's `TypeId` matches its
    /// position in the vec. Use [`Self::add_type`] (or its
    /// historical alias [`Self::push_type`]) to append; the
    /// public field stays accessible for read-side iteration but
    /// mutating it skips the invariant guard.
    ///
    /// Kept `pub` for the dozens of read-side iterations that scan
    /// `.types` directly (LSP, codegen, pretty-print, assignability).
    /// Writes route exclusively through [`Self::add_type`] and
    /// [`Self::types_def_mut`] — the only in-place mutation site is
    /// `stdlib_class::register_class`
    /// which patches a method list onto an already-registered
    /// class definition. External code that pushes into `.types`
    /// directly silently breaks the `id == index` invariant.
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
    pub reserved_types: std::collections::HashSet<TypeId>,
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
    string_index: std::collections::HashMap<String, StringId>,
    /// TypeIds whose LLVM representation is a 32-bit handle (not
    /// a heap struct). Populated by `axle_sema::stdlib_class` when
    /// it synthesises stdlib classes from metadata — the native FFI
    /// side treats each class instance as an `i32` registry index
    /// (`__axle_stdlib_xxx_Foo_new` returns one, `_get/_set/...`
    /// consume one), so the Axle side follows suit.
    ///
    /// Kept `pub` for the read-side `.contains(&ty)` queries
    /// (`axle_codegen::ProgramCodegen::is_stdlib_handle_class`,
    /// `transforms::escape::promoter`). Writes funnel through
    /// [`Self::add_stdlib_handle_class`] so external code
    /// can't accidentally smuggle a non-handle TypeId into the
    /// set and break the i32-vs-pointer ABI.
    pub stdlib_handle_classes: std::collections::HashSet<TypeId>,
    /// Every class `TypeId` synthesised from stdlib metadata (handle,
    /// value, or namespace). Their ctor/method bodies are compiled once
    /// into the embedded `stdlib.bc` with a **frozen** struct layout, so
    /// codegen must reproduce that exact layout in the user unit — a
    /// per-program layout optimisation (e.g. `tagless_classes`) would
    /// diverge from the baked offsets and misread fields across the crate
    /// boundary. `rtti_layout` reads this to keep every stdlib class's
    /// RTTI header. Populated by `axle_sema::hir_builder::stdlib_class`.
    pub stdlib_classes: std::collections::HashSet<TypeId>,
    /// Per handle class (a member of [`Self::stdlib_handle_classes`]) →
    /// the [`FunctionId`] of its native `close` teardown, when it declares
    /// one. Populated by `axle_sema::stdlib_class::synthesize`. Read by
    /// `hir_passes::drop_insertion` to stamp a single scope-exit
    /// [`crate::HirStmtKind::CloseStdlibHandle`] on the sole owner of a
    /// handle local. A class absent from this map is torn down by no one
    /// (a leak, never a double-free — the conservative direction, since
    /// `handles::release` double-frees an aliased `i64`). Keyed by the
    /// class TypeId; the resolved `FunctionId` is copied onto the emitted
    /// statement so codegen needs no second lookup.
    pub stdlib_handle_teardowns: std::collections::HashMap<TypeId, FunctionId>,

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
    pub type_modules: std::collections::HashMap<TypeId, String>,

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
    pub stdlib_opaque_returns: std::collections::HashSet<FunctionId>,
    /// TypeIds of the *stdlib-synthesised* exception types (a subset of
    /// all [`HirTypeDef::Exception`] types — user exceptions are excluded).
    /// Throwability itself is the `Exception` variant ([`Self::class_is_throwable`]);
    /// this narrower set marks only the stdlib ones, whose local `TypeId`
    /// differs from the user program's for the same class. Codegen's
    /// `throw` lowering reads it to route a stdlib-exception throw through
    /// the runtime's name→id registry (`axle_native_throw`) instead of the
    /// raw id, so a `catch` matches across the crate boundary. Populated by
    /// `axle_sema::stdlib_class::synthesize`.
    pub stdlib_exception_classes: std::collections::HashSet<TypeId>,
    /// High-water mark of the program-wide [`HirNodeId`] space. Sema's
    /// `LowerCtx` mints ids during AST→HIR conversion and publishes its mark
    /// here; Phase 2 passes that introduce nodes afterwards (`inline_trivial`
    /// cloning a trivial-fn body into a call site) mint on top of it through
    /// [`Self::alloc_node_id`] / [`Self::take_node_id_allocator`].
    ///
    /// Private, and moved only by that minting API: node-id uniqueness is
    /// what the ten `HirNodeId`-keyed tables above rest on, so a hand-written
    /// rewind of the counter would re-issue an id already carried by a live
    /// node and silently merge two nodes' stamped facts. Read it with
    /// [`Self::node_id_watermark`], publish a producer's own mark with
    /// [`Self::set_node_id_watermark`].
    node_ids: node_id_alloc::NodeIdWatermark,
    /// Functions whose body **may** propagate an exception to the
    /// caller — either through a direct `throw` statement, a `throws T`
    /// declaration, or a transitive call to another function in this
    /// set. Populated by `axle_sema::hir_builder::may_throw::compute`
    /// after the structural passes run.
    ///
    /// Codegen's polling-model post-call check
    /// (`emit_post_call_unwind_check`) consults this set to skip the
    /// `axle_has_exception` check on calls whose callee is proven
    /// non-throwing. Functions absent from the set never throw under
    /// any reachable execution.
    ///
    /// Conservatism: native / extern / unresolved targets are treated
    /// as members of this set (they may throw arbitrarily), so an
    /// empty set just means "no analysis ran" — the codegen still
    /// instruments every call.
    pub may_throw: std::collections::HashSet<FunctionId>,

    /// User functions whose body unconditionally terminates in a
    /// `throw` on every path — error-reporting helpers that never
    /// return normally. Codegen stamps the LLVM `cold` attribute on
    /// these (`functions/declare.rs`) so the optimiser lays their
    /// call sites out of the hot path and weights branches that reach
    /// them as unlikely. Populated by `axle_sema::hir_analyses::cold_fn`;
    /// empty just means "no analysis ran" — `cold` is advisory, so a
    /// miss only costs a layout hint, never correctness.
    pub cold_functions: std::collections::HashSet<FunctionId>,

    /// Per-`if` "which arm is provably always-cold" hint, keyed by the
    /// `if`'s **condition** node id. An entry is present only for an `if`
    /// whose `then` **or** `else` arm leaves via `throw` (or an
    /// unconditional call to a [`Self::cold_functions`] member) on every
    /// path — never both, never neither. Populated by
    /// `axle_sema::hir_analyses::cold_fn`; codegen's `stmt::if_stmt`
    /// lowering reads it to attach a `!prof` `branch_weights` node steering
    /// the optimiser away from the cold arm. Advisory only (a wrong or
    /// absent value pessimises, never miscompiles); an absent key means the
    /// conservative `ColdArm::Neither` (no weight). Rebuilt every compile;
    /// not serialised.
    pub cold_if_arms: std::collections::HashMap<HirNodeId, crate::stmt::ColdArm>,

    /// Class `TypeId`s with a **synthesised** (not user-written)
    /// destructor, written by `synth_dtor::run`. The arena owned-graph
    /// promotion promotes only these (their dtor is elidable). Rebuilt
    /// every compile; not serialised.
    pub synth_dtor_classes: std::collections::HashSet<TypeId>,

    /// Per-function memory-effect / purity summary, populated by
    /// `axle_sema::hir_analyses::purity`. Drives `memory(...)`,
    /// `nofree`, `nosync` LLVM attributes; an absent key means the
    /// conservative default.
    pub purity: std::collections::HashMap<FunctionId, PurityInfo>,

    /// Per-function termination summary, populated by
    /// `axle_sema::hir_analyses::termination`. Drives `willreturn` /
    /// `mustprogress`.
    pub termination: std::collections::HashMap<FunctionId, TerminationInfo>,

    /// `HirNodeId`s of `Call` expressions in tail position.
    /// Codegen consults this set after `build_call` and stamps the
    /// LLVM `tail` qualifier on the call site. Sema's
    /// `analysis::tail_call::compute` is the sole writer.
    pub tail_call_sites: std::collections::HashSet<HirNodeId>,

    /// Allocation-node ids whose constructor `ctor_inline` spliced in as
    /// field-init statements; codegen's `lower_alloc` skips `invoke_ctor`
    /// for them (still emitting alloca / zero-init / RTTI). Not serialised.
    pub inlined_ctor_sites: std::collections::HashSet<HirNodeId>,

    /// `HirNodeId`s of `ArithBinary` `Div` / `Mod` nodes whose signed UB
    /// guard (the `divisor == 0` **and** `INT_MIN / -1` overflow checks)
    /// is provably dead because the divisor is proven `>= 1` — a positive
    /// integer literal, or a local whose `let` init is a literal `>= 1`
    /// and every write to it is a non-negative monotone add. Codegen's
    /// `ops::arith` reads this set and drops the guard for a listed node,
    /// so the `idiv`'s panic edge no longer blocks LLVM loop scheduling.
    /// Sema's `hir_analyses::div_guard` is the sole writer; an empty set
    /// (the default, and what an un-run pass leaves) keeps every guard —
    /// correct, just unoptimised. Rebuilt every compile; not serialised.
    pub div_guard_safe: std::collections::HashSet<HirNodeId>,

    /// Signed integer `Div` / `Mod` nodes whose **divisor is loop-invariant**
    /// (a parameter, or a local neither assigned nor address-taken inside any
    /// enclosing loop) and which sit **inside a loop**. Codegen replaces the
    /// per-iteration hardware `idiv` with a magic-multiply sequence whose
    /// `(M, shift)` are computed once — `axle_sdiv_magic(divisor)`, hoisted out
    /// of the loop by LLVM's LICM (the call is `memory(none)`) — leaving only a
    /// multiply in the body. Sema's `hir_analyses::loop_invariant_divisor` is
    /// the sole writer; an empty set (the default / un-run pass) keeps the
    /// hardware `idiv` — correct, just unoptimised. Rebuilt every compile.
    pub loop_invariant_divisors: std::collections::HashSet<HirNodeId>,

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
    /// Sema's `hir_analyses::range` is the sole writer; an empty map (the
    /// default, and what an un-run pass leaves) keeps every guard and the
    /// signed form — correct, just unoptimised. The lattice only ever
    /// tightens what is recorded, never widens a stored bound past what was
    /// proven. Rebuilt every compile; not serialised (mirrors
    /// [`Self::div_guard_safe`]).
    pub nonneg_values: std::collections::HashMap<HirNodeId, Interval>,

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
    /// Recursion needs no special case: a call to a function with no summary yet
    /// reads ⊤, so a cycle's return join contains ⊤ and is never published. Every
    /// published interval is therefore derived from ⊤ or from an already-sound
    /// one, which makes each element of the chain sound by induction and stopping
    /// early a loss of precision only.
    ///
    /// Written by `axle_sema::hir_analyses::nonneg_params`, read by
    /// `hir_analyses::range` at a `Call` node. An absent entry reads as ⊤.
    pub fn_return_bounds: std::collections::HashMap<FunctionId, HirReturnBound>,

    /// Call-argument nodes whose proven interval codegen must **not**
    /// turn into an `llvm.assume`, because nothing in the callee can
    /// act on it: the parameter the argument feeds is never compared,
    /// branched on, or used as an index, anywhere the callee's own
    /// calls can carry it either.
    ///
    /// An assume is a fact handed to LLVM, and one it cannot use is
    /// four instructions per call — the two `icmp`s and the two
    /// `llvm.assume`s — that survive to ISel at `-O0`. `ArrayList.add`
    /// is the shape that motivated it: `add(list, value)`'s stored
    /// element carries a proven range and the callee only writes it to
    /// a slot, while twenty lines away the identical stamp on
    /// `get(index)` is what folds the bounds guard away.
    ///
    /// # Which way "conservative" runs
    ///
    /// The set is **negative**, and that is the whole design. An assume
    /// removed in error costs a real bounds elision and makes the
    /// binary slower — a silent pessimisation, not a crash, so nothing
    /// downstream would report it. So an empty set (the default, and
    /// what an un-run pass leaves) reproduces the emit-everything
    /// behaviour exactly: the pass can only ever *withhold* a fact it
    /// has positively shown to be inert, and a callee it cannot resolve
    /// — indirect, trait-dispatched, builtin, or native and bodiless —
    /// keeps its assume.
    ///
    /// Keyed by `HirNodeId` like [`Self::nonneg_values`], whose entries
    /// it filters; a stale or colliding key can only drop an assume,
    /// never invent one. `hir_analyses::assume_utility` is the sole
    /// writer. Rebuilt every compile; not serialised.
    pub assume_suppressed: std::collections::HashSet<HirNodeId>,

    /// The `HirNodeId` of every call whose **conditional fault** the relational
    /// engine discharged — a callee that faults (throws, returns null, traps)
    /// only when a relational guard holds, at a site where that guard is proven
    /// false.
    ///
    /// `recv.get(i) ?? d` and `recv.set(i, v)` are the instances that pay for
    /// themselves today, but the mechanism is not about containers: any function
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
    pub discharged_faults: std::collections::HashSet<HirNodeId>,

    /// Per class, the field relations its own methods provably maintain — see
    /// [`HirClassInvariant`]. What a container's internal `self.data[slot]` rests
    /// on, and the most expensive thing the relational engine derives.
    ///
    /// `hir_analyses::relational::invariant` is the sole writer, and it publishes
    /// only what its assume-guarantee fixpoint **verified**: an absent class
    /// (the default, and what an un-run pass leaves) claims nothing, so a missing
    /// entry costs an optimisation and never a bound. Unlike
    /// [`HirFunction::accessor`] this survives monomorphisation — an edge names
    /// field indices, and a generic class's instances share its field layout.
    pub class_invariants: std::collections::HashMap<TypeId, Vec<HirClassInvariant>>,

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
    /// `hir_analyses::relational` is the sole writer. Rebuilt every compile; not
    /// serialised.
    pub call_interface_facts: std::collections::HashMap<HirNodeId, Dbc>,

    /// Per function, the precondition it may **assume at entry**: the
    /// [`axle_sema_kernel::relational::intersect`] of
    /// [`Self::call_interface_facts`] over every one of its call sites — what
    /// *every* caller guarantees, each at its loosest bound.
    ///
    /// Sound only under a closed world: an entry absent for a function whose
    /// callers cannot all be enumerated (an indirect or trait-dispatched call
    /// reaches it through a dispatch row, escaping the call-site scan) — the writer
    /// fails closed by recording nothing there. An empty store assumes nothing.
    ///
    /// `hir_analyses::relational` is the sole writer. Rebuilt every compile; not
    /// serialised.
    pub fn_entry_facts: std::collections::HashMap<FunctionId, Dbc>,

    /// Per function, its **postcondition**: the
    /// [`axle_sema_kernel::relational::summarize`] of the state proven at its
    /// exits, projected onto the same canonical interface keys, so a caller can
    /// [`axle_sema_kernel::relational::instantiate_into`] it at any call site by
    /// substituting actuals for formals.
    ///
    /// `hir_analyses::relational` is the sole writer. Rebuilt every compile; not
    /// serialised.
    pub fn_exit_summaries: std::collections::HashMap<FunctionId, Dbc>,

    /// Per `Call` expression (`HirNodeId`), the owned-local scope-exit
    /// cleanups that were active at that call point, in LIFO drop order.
    /// When a callee throws and the exception propagates out of the
    /// frame with **no enclosing try-scope**, codegen's synthesized
    /// post-call unwind edge re-emits these — the normal-exit edge runs
    /// them as ordinary HIR statements, but the unwind edge bypasses the
    /// statement list, so without this it would leak every owned local
    /// (`Shared<T>` dec, `T[]` free, `DropOwnedObject`, `StackDtor`, …).
    /// Sema's `hir_passes::drop_insertion` is the sole writer; it stamps
    /// every call (the may-throw filter is codegen's existing
    /// `skip_check`, so a non-throwing call's entry is simply never read).
    pub call_site_unwind_cleanups: std::collections::HashMap<HirNodeId, Vec<crate::stmt::HirStmt>>,

    /// For each class `TypeId`, the list of every class whose `base`
    /// chain reaches it (transitively), starting with the parent
    /// itself. Codegen's exception dispatch reads `subclass_closure[Expected]`
    /// instead of recomputing the transitive closure per catch arm.
    /// Sema's `analysis::subclass_closure::run` is the sole writer.
    pub subclass_closure: std::collections::HashMap<TypeId, Vec<TypeId>>,

    /// Trait dispatch rows, keyed by `(trait, class)`. For a
    /// class that implements `trait`, the entry lists the concrete
    /// `FunctionId` to run for each trait method, indexed in the
    /// same order as `HirTypeDef::Trait.methods`. Codegen selects
    /// the row by the receiver's runtime `__type_id` and indexes it by
    /// the call's `method_index`. Empty until the trait-dispatch-row
    /// analysis fills it; the field exists ahead of that so call sites
    /// don't churn. Sema's trait-dispatch-row pass is the sole writer.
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
    pub trait_dispatch_rows: std::collections::HashMap<(TypeId, TypeId), Vec<FunctionId>>,

    /// For each trait `TypeId`, every concrete type whose runtime
    /// `__type_id` implements it (class implementers plus `trait_box_synth`
    /// value boxes), sorted by `TypeId.0`. Codegen's `x is Trait`
    /// membership test reads `trait_impl_closure(trait)` instead of
    /// re-deriving the set from `trait_dispatch_rows` (CONV-001) — the trait-side
    /// mirror of `subclass_closure`. Sole writer: sema's
    /// `hir_analyses::trait_impl_closure`, run after `trait_box_synth`.
    pub trait_impl_closure: std::collections::HashMap<TypeId, Vec<TypeId>>,

    /// Classes proven **monomorphic** — never observed through their
    /// runtime `__type_id` tag (no base, no subclass, no trait, never the
    /// receiver of an `is` check or trait dispatch). Codegen drops the
    /// leading RTTI header slot for these, halving the width of a small
    /// leaf object (e.g. a `{ i32 tag, i64 value }` `Node` becomes
    /// `{ i64 value }`) and eliding its dead tag store. Stored as the
    /// **negative** set so the default (empty, analysis un-run) keeps the
    /// header on every class — the safe, current behaviour. Sole writer:
    /// sema's `hir_analyses::rtti_layout`; read only through
    /// `ProgramCodegen::class_has_rtti_header`.
    pub tagless_classes: std::collections::HashSet<TypeId>,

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
    pub layout_repr: std::collections::HashMap<TypeId, LayoutRepr>,

    /// Physical slot of each field, by declaration index, for every type whose
    /// fields are laid out in an order other than the one they were written in.
    ///
    /// `field_slots[&ty][logical]` is the position that field occupies in the
    /// emitted struct body. Packing a type by descending alignment removes the
    /// padding declaration order leaves behind — a `{ i8, i64, i8 }` written as
    /// such costs 24 bytes, of which 14 are padding, and 16 when packed.
    ///
    /// A **side table keyed by type, not a field on `HirField`**, for the same
    /// reason [`Self::tagless_classes`] is a set: the default — an absent entry
    /// — is the identity permutation, so an un-run analysis lays every type out
    /// exactly as it did before. A layout optimisation must degrade to *no*
    /// optimisation, never to a wrong offset.
    ///
    /// A type present here is one sema decided to permute; a type absent from
    /// it is not "unanalysed" but "laid out as declared", and the two are the
    /// same thing to every reader. Sole writer: `hir_analyses::field_layout`;
    /// read only through `ProgramCodegen::phys_field_index`, the single
    /// translation point between a source field index and an LLVM slot.
    pub field_slots: std::collections::HashMap<TypeId, Vec<u32>>,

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
    pub inline_fields: std::collections::HashMap<TypeId, std::collections::HashSet<u32>>,

    /// For each class `TypeId`, whether a fresh allocation of it needs
    /// a pre-ctor `memset(self, 0)`. `true` (the conservative value,
    /// also returned for any absent key) when the type has no
    /// registered ctor or its ctor does not provably initialise every
    /// field (`!ctor_inits_all`); `false` when the ctor writes every
    /// field on the straight-line path. Codegen's `alloc/heap.rs`
    /// reads this by `TypeId` at every `new T(args)` site — both the
    /// `*Alloc` HIR nodes and the bare-`Foo(args)` constructor-call
    /// path — instead of re-combining the `constructors` index with
    /// `ctor_inits_all`. Sema's `analysis::zero_init::run` is the sole
    /// writer; it must run after `ctor_init` (it reads `ctor_inits_all`).
    pub requires_zero_init: std::collections::HashMap<TypeId, bool>,

    /// `true` when at least one `HirCallTarget::VectorBuiltin` exists
    /// in the program — i.e. the user code actually invokes a SIMD
    /// op via the surface syntax (`f32x8.splat(...)` etc.).
    ///
    /// Codegen's `main_prologue::emit_simd_init` consults this flag
    /// and skips the `__axle_simd_init` call entirely for programs
    /// that never touch SIMD. The skip saves ~80 cycles of `cpuid` +
    /// 16 atomic stores at process startup — small absolute, but the
    /// entire population of non-SIMD binaries pays it without the gate.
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

    /// Set by sema whenever a `throw` / `try` / `catch` block is built.
    /// Codegen's `main_prologue::emit_class_registry` skips the
    /// per-throwable-class `axle_register_exception_class` sequence for
    /// programs with no user-level exception handling. An uncaught native
    /// throw still aborts cleanly via `axle_unhandled_exception` — the
    /// registry is only consulted by `axle_native_throw` when a catch site
    /// needs the class id, and without any `catch` it is dead weight.
    pub uses_exceptions: bool,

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

    /// `when T : Bound { … }` conditional-method templates (one per gated
    /// method on a generic class). Each carries the `TypeParam`-typed template
    /// `function` plus the gate (`param_idx`, `bound_trait_ids`);
    /// `stdlib_class::instantiate` clones the method into a `Class<Arg>`
    /// instance only when `Arg` satisfies every bound (else a call is `E0015`).
    pub class_when_methods: Vec<WhenMethod>,

    /// Primitive→trait coercion boxes (§5.11.5); `trait_box_synth`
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
    /// Rebuilt every compile; not serialised.
    pub address_taken: std::collections::HashSet<FunctionId>,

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
    pub owned_string_array_fields: std::collections::HashSet<(TypeId, u32)>,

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
    /// `axle_sema::hir_analyses::thread_locality`. Rebuilt every compile;
    /// not serialised.
    pub thread_local_shared_classes: std::collections::HashSet<TypeId>,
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

    /// Overwrite the function at `id` with `hf`, preserving the id.
    /// Used by the `hir_builder::LowerDeclarationsVisitor` to fill in the body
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
    /// [`Self::push_type`] — the API surface uses `add_*` for
    /// invariant-maintaining mutators and `push_*` for the alias
    /// names that existing call sites use.
    pub fn add_type(&mut self, def: HirTypeDef) -> TypeId {
        self.push_type(def)
    }

    /// In-place mutator for an already-registered type definition.
    /// Escape hatch for `axle_sema::stdlib_class::register_class`,
    /// which allocates a class TypeId before knowing its method list,
    /// then patches the methods in once they're synthesised. Returns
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
    /// only `axle_sema::stdlib_class` should call this — every
    /// codegen path that decides between i32-handle ABI and heap
    /// pointer ABI consults [`Self::stdlib_handle_classes`] as
    /// the source of truth.
    pub fn add_stdlib_handle_class(&mut self, id: TypeId) {
        self.stdlib_handle_classes.insert(id);
    }

    /// Register `close_fid` as the native-`close` teardown of handle class
    /// `id`. Only `axle_sema::stdlib_class::synthesize` should call this,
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
    /// Only `axle_sema::stdlib_class::synthesize` should call this —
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

    /// Add a top-level global and return its [`GlobalId`]. The id is
    /// the index into `globals`, kept in lockstep here so no caller
    /// open-codes the `GlobalId::new(globals.len())` computation — the
    /// failure mode of a direct `globals.push` that forgets to
    /// recompute the id, shifting the id↔slot mapping
    /// `HirExprKind::Global` reads. The incoming `g.id` is overwritten.
    pub fn push_global(&mut self, mut g: HirGlobal) -> crate::ids::GlobalId {
        let id = crate::ids::GlobalId::new(self.globals.len() as u32);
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

    // Read-side accessors (function, type_def, lambda, string,
    // may_throw_for, class_base, method_fn_id) live in [`queries`];
    // node-id minting in [`node_id_alloc`], the uniqueness audit over
    // the ids it hands out in [`node_id_uniqueness`]. Debug-only
    // invariants (assert_well_formed, validate_references) live in
    // [`invariants`].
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
    use super::*;
    use crate::stmt::HirBlock;
    use crate::ty::HirType;
    use axle_diagnostics::Span;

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
            id: crate::ids::GlobalId::new(999),
            name: name.into(),
            ty: HirType::I32,
            init: HirConstValue::Int(0),
            span: Span::dummy(),
        };
        assert_eq!(p.push_function(f("a")), FunctionId::new(0));
        assert_eq!(p.push_type(alias("A")), TypeId::new(0));
        assert_eq!(p.push_global(g("G")), crate::ids::GlobalId::new(0));
        assert_eq!(p.push_function(f("b")), FunctionId::new(1));
        assert_eq!(p.push_function(f("c")), FunctionId::new(2));
        assert_eq!(p.push_type(alias("B")), TypeId::new(1));
        let gid = p.push_global(g("H"));
        assert_eq!(gid, crate::ids::GlobalId::new(1));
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
