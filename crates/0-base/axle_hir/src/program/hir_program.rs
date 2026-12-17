//! The `HirProgram` container: every id-addressed table and every program-wide
//! fact a sema pass stamps.
//!
//! Entry invariant: the id-addressed tables are append-only through the doors
//! in `doors.rs`, which mint each id from the table length. Exit: a fact is
//! written through its door in `fact_doors.rs` and read bare; an absent or empty
//! fact is the conservative answer for its reader, named on the field.

use std::collections::{HashMap, HashSet};

use axle_common::SimdCapabilities;
use axle_hir_core::ids::{FunctionId, HirNodeId, StringId, TypeId};
use axle_hir_core::ty::LayoutRepr;
use axle_hir_core::verdict::{ColdArm, ErrorRanks, PurityInfo, TerminationInfo};
use axle_interval::Interval;

use axle_sema_kernel::relational::Dbc;

use super::facts::class_invariant::HirClassInvariant;
use super::facts::loop_guard::HirLoopGuardRanges;
use super::facts::ownership_proofs::OwnershipProofs;
use super::facts::return_bound::HirReturnBound;
use super::mint::node_id_alloc::NodeIdWatermark;
use super::model::dispatch_tables::{
    ImplMethod, TraitBoxRow, TraitDefaultImpl, TraitEdgeArgs, WhenMethod,
};
use super::model::function::HirFunction;
use super::model::lambda::HirLambda;
use super::model::type_def::{HirGlobal, HirTypeDef};
use super::query::trait_call_arms::TraitCallSlot;
use super::AnalysesRun;

/// Top-level HIR container.
///
/// **Write-once contract.** The id-addressed tables are append-only through the
/// `push_*` / `set_*` / `intern_string` doors (`table[id.0].id == id`);
/// `assert_well_formed` re-checks density in debug builds. A direct push shifts
/// the id-to-slot mapping.
///
/// **Derived tables.** The `HirNodeId`-keyed maps and the analysis sets are
/// rebuilt by every compilation and never serialised: a body carried in the
/// stdlib metadata arrives with them empty and the owning pass refills them.
#[derive(Debug, Clone, Default)]
pub struct HirProgram {
    /// Top-level user functions plus stdlib synthesis; `functions[fid.0].id == fid`,
    /// which `ProgramCodegen` relies on. Appended through [`Self::push_function`].
    pub functions: Vec<HirFunction>,
    /// User-defined types (struct / class / trait / enum / alias); each `TypeId`
    /// is its position. Scanned directly by the LSP, codegen and assignability;
    /// written through [`Self::add_type`] (append) and [`Self::types_def_mut`].
    pub types: Vec<(TypeId, HirTypeDef)>,
    /// The type slots pass 1 has **reserved** and no lowering has filled in.
    ///
    /// A reservation carries its declared kind and nothing else (see
    /// [`HirTypeDef::reserved`]): a *kind* question is answerable from it, a
    /// *contents* question is not. [`Self::resolved_def`] refuses a reserved slot
    /// so a rule over fields, variants, methods or base cannot read emptiness as
    /// an answer — `.iter().all(…)` over nothing is `true`, and for
    /// [`Self::is_inert_value_type`] that is a double free. Filled by
    /// [`Self::reserve_type`], emptied by [`Self::set_type`].
    pub reserved_types: HashSet<TypeId>,
    pub lambdas: Vec<HirLambda>,
    /// Top-level `let` / `const` bindings, addressed by [`axle_hir_core::ids::GlobalId`].
    pub globals: Vec<HirGlobal>,
    /// Interned string literals addressed by `StringId`.
    pub strings: Vec<String>,
    /// Reverse index `string bytes -> StringId` for O(1) deduplication, kept in
    /// lockstep with `strings` by `intern_string`.
    pub(super) string_index: HashMap<String, StringId>,
    /// TypeIds whose LLVM representation is an `i64` handle, not a heap struct:
    /// the native FFI side treats each instance as the address of a boxed Rust
    /// value widened to an integer, so the Axle side carries the integer.
    /// Populated from metadata by `hir_builder::stdlib_class` through
    /// [`Self::add_stdlib_handle_class`], so a non-handle TypeId cannot break
    /// the integer-versus-pointer ABI.
    pub stdlib_handle_classes: HashSet<TypeId>,
    /// Every class `TypeId` synthesised from stdlib metadata (handle, value or
    /// namespace). Their bodies are compiled once into the embedded `stdlib.bc`
    /// with a **frozen** struct layout that the user unit must reproduce, so a
    /// per-program layout optimisation would diverge from the baked offsets.
    /// `rtti_layout` reads this to keep every stdlib class's RTTI header.
    pub stdlib_classes: HashSet<TypeId>,
    /// Per handle class (a member of [`Self::stdlib_handle_classes`]), the
    /// [`FunctionId`] of its native `close` teardown, if declared. `drop_insertion`
    /// stamps a scope-exit [`crate::stmt::HirStmtKind::CloseStdlibHandle`] from it on
    /// the sole owner of a handle local. Absent means torn down by no one: a
    /// leak, never a double free (`handles::release` double-frees an aliased `i64`).
    pub stdlib_handle_teardowns: HashMap<TypeId, FunctionId>,
    /// Per type, the module that **declares** it (`"std/net"`), where known — the
    /// one identity of a type that survives leaving this compilation. A `TypeId`
    /// is per program and a bare name is unique only by coincidence, while the
    /// stdlib merges per-module bitcode blobs: two modules declaring one class
    /// name would hand LLVM one label for two layouts. Read by codegen when it
    /// mints a name (`axle_codegen_lowering::read::class::qualified_name`).
    ///
    /// **Declaring, never compiling:** a class declared in `std/net` and named
    /// from `std/io` is synthesised into the *using* module's HIR, so keying on
    /// the compiling module would give one type two labels. Absent falls back to
    /// the bare name.
    pub type_modules: HashMap<TypeId, String>,
    /// Stdlib methods whose result carries **no ownership proof**: an Axle body
    /// (not an `#[axle_native]` shim) that hands back a field of its receiver,
    /// compiled into `stdlib.bc` / `runtime.bc` where this compilation can
    /// neither read it nor trust a shim's malloc contract.
    ///
    /// `Exception::getMessage` is `return self.message`; treating its result as
    /// owned makes the caller free the exception's own field, a glibc abort once
    /// the result is bound. The same body shape on any single-owner type aborts
    /// alike, so the set is not keyed on the return type.
    ///
    /// Direction: a member is **not** an owned producer, so an Axle-bodied method
    /// that really allocates leaks rather than crashes. Absence keeps the
    /// signature-only inference (`native_string_fns`), so no shim is affected.
    /// Populated by `stdlib_class::native_fn` from
    /// `HirFunctionExport::returns_borrowed_field`.
    pub stdlib_opaque_returns: HashSet<FunctionId>,
    /// Stdlib functions whose result is, whole, the argument at this position
    /// (a method's receiver is `0`): an Axle body the stdlib build solved as
    /// handing one back (`StringBuilder::append` and the `ProcessBuilder`
    /// setters are `return self`).
    ///
    /// The function reaches this compilation bodiless, and a bodiless result
    /// reads as fresh: `let c = b.addArg(x)` would make `c` a second owner of
    /// `b` and release the builder twice. An entry makes the result alias that
    /// argument, exactly as a visible `return self` does.
    ///
    /// Direction: absence is the fresh reading. Populated by
    /// `stdlib_class::native_fn` and `stdlib_class::free_function` from
    /// `HirFunctionExport::returned_argument`.
    pub stdlib_returned_arguments: HashMap<FunctionId, usize>,
    /// Functions a call to which **re-raises an exception its producer
    /// captured** (`Thread.join` re-stashes whatever the body threw). The
    /// declared `!` set cannot carry it: the raise is *dynamic*. `may_throw`
    /// seeds from this set as from `Await`; a missing entry skips the post-call
    /// poll and loses the exception silently. Populated where the verb is
    /// synthesised, never recovered from a name.
    pub reraises_captured_exception: HashSet<FunctionId>,
    /// The *stdlib-synthesised* exception types (a subset of all
    /// [`HirTypeDef::Exception`] types), whose local `TypeId` differs from the
    /// user program's for the same class. Codegen's `throw` lowering routes these
    /// through the runtime's name-to-id registry (`axle_native_throw`) so a
    /// `catch` matches across the crate boundary. Throwability itself is the
    /// `Exception` variant ([`Self::class_is_throwable`]).
    pub stdlib_exception_classes: HashSet<TypeId>,
    /// High-water mark of the program-wide [`HirNodeId`] space. Sema's
    /// `LowerCtx` publishes its mark here; later passes that introduce nodes
    /// mint on top of it through [`Self::alloc_node_id`] /
    /// [`Self::take_node_id_allocator`].
    ///
    /// Private and moved only by that API: node-id uniqueness is what the
    /// `HirNodeId`-keyed tables rest on, and a hand-written rewind would re-issue
    /// an id a live node carries and silently merge two nodes' stamped facts.
    /// Read with [`Self::node_id_watermark`], publish with
    /// [`Self::set_node_id_watermark`].
    pub(super) node_ids: NodeIdWatermark,
    /// Each exception class, densely ranked most-derived-first — the domain an
    /// escaping set is indexed on. Written by `hir_analyses::error_numbering`.
    pub errors: ErrorRanks,
    /// User functions whose body terminates in a `throw` on every path. Codegen
    /// stamps LLVM `cold` on these so call sites lay out off the hot path. Filled
    /// by `hir_analyses::cold_fn`, written through [`Self::set_cold_functions`];
    /// `cold` is advisory, so a miss costs a layout hint, never correctness.
    pub cold_functions: HashSet<FunctionId>,
    /// Per-`if` hint of which arm is provably always cold, keyed by the `if`'s
    /// **condition** node id. Present only when exactly one of `then` / `else`
    /// leaves via `throw` (or an unconditional call to a [`Self::cold_functions`]
    /// member) on every path. Codegen's `stmt::if_stmt` attaches `!prof`
    /// `branch_weights` from it. Advisory (a wrong value pessimises, never
    /// miscompiles); an absent key is `ColdArm::Neither`.
    pub cold_if_arms: HashMap<HirNodeId, ColdArm>,
    /// Conditions of the `if` statements that choose between two cheap scalars
    /// by comparing two loaded values inside a loop, keyed like
    /// [`Self::cold_if_arms`]. Filled by `hir_analyses::loops::unpredictable_branch`;
    /// codegen attaches `!unpredictable` so the choice stays a conditional move.
    /// Advisory; absent is [`axle_hir_core::verdict::BranchPredictability::Unknown`]. Written
    /// through [`Self::set_unpredictable_branches`].
    pub unpredictable_branches: HashSet<HirNodeId>,
    /// Per-function memory-effect summary from `hir_analyses::purity`, driving
    /// `memory(...)`, `nofree` and `nosync`; an absent key is the conservative
    /// default.
    pub purity: HashMap<FunctionId, PurityInfo>,
    /// Per-function termination summary from `hir_analyses::termination`,
    /// driving `willreturn` / `mustprogress`.
    pub termination: HashMap<FunctionId, TerminationInfo>,
    /// The proven [`Interval`] of every integer expression the `range` analysis
    /// proved `>= 0`, keyed by `HirNodeId`, recorded only where codegen reads it:
    /// a `Call` argument (`llvm.assume(arg >= lo)`, plus `<= hi` when `hi` is
    /// finite rather than [`axle_interval::POS_INF`]) and a `Div` /
    /// `Mod` operand (`urem` / `udiv` when *both* operands are listed).
    ///
    /// Two doors (CONV-040): `hir_analyses::range` **replaces** it
    /// ([`Self::set_nonneg_values`]), then `hir_analyses::nonneg_params`
    /// **extends** it ([`Self::extend_nonneg_values`]) with the interprocedural
    /// marks only it can prove; the schedule keeps `range` first because a later
    /// replace would wipe them. Empty keeps every guard and the signed form:
    /// correct, just unoptimised.
    pub nonneg_values: HashMap<HirNodeId, Interval>,
    /// Per `while` guard, the intervals of its two comparison operands, keyed by
    /// the guard's `HirNodeId`; only `hir_analyses::short_trip` reads them, as a
    /// trip-count ceiling. Two doors mirroring [`Self::nonneg_values`]:
    /// `range` **replaces** ([`Self::set_loop_guard_ranges`]), `nonneg_params`
    /// **extends** ([`Self::extend_loop_guard_ranges`]). Absent refines nothing.
    pub loop_guard_ranges: HashMap<HirNodeId, HirLoopGuardRanges>,
    /// Per function, what its return value is proven to be **given** an interval
    /// its integer parameters stay within — the premise travels with the result.
    ///
    /// A mixer `s = (s * 48271) % M` returns `[0, M-1]` for a seed in `[0, M-1]`
    /// and **top otherwise** (no upper bound overflows the product, no lower one
    /// lets the signed `%` take the dividend's sign). `range` reads the summary
    /// only where every integer argument is proven inside the premise: the callee
    /// assumes, the caller proves. That breaks the cycle `s = mix(s, …)`, where a
    /// `Call` read as top leaves the caller's local top from the second iteration.
    /// `hir_analyses::return_summary` carries the induction, recursion included.
    ///
    /// Written by `nonneg_params`, read by `range` at a `Call`. Absent reads as top.
    pub fn_return_bounds: HashMap<FunctionId, HirReturnBound>,
    /// The `HirNodeId` of every call whose **conditional fault** the relational
    /// engine discharged: a callee that faults (throws, returns null, traps) only
    /// when a relational guard holds, at a site where that guard is proven false.
    ///
    /// The bridge from the dataflow proof to `fault_lower`, whose syntactic
    /// dominating-guard walk cannot see a bound established only in the flow: a
    /// member is treated as a dominating guard and the call retargets to the
    /// happy path. Sole writer `hir_analyses::relational`; empty discharges
    /// nothing, so a miss costs an optimisation, never a bound.
    pub discharged_faults: HashSet<HirNodeId>,
    /// Per class, the field relations its own methods provably maintain — see
    /// [`HirClassInvariant`]. The field-only projection of the relational
    /// engine's invariants; `hir_analyses::relational::invariant` is the sole
    /// writer and publishes only what its assume-guarantee fixpoint **verified**,
    /// so an absent class claims nothing.
    ///
    /// Its one production reader is the pass-effect fingerprint (`hash_program`)
    /// behind the `--emit=decisions` journal's "did this pass change anything";
    /// the tier that consumes the invariants reads them in the analysis's own
    /// vocabulary. Dropping the projection would report `relational` as inert on
    /// every program whose only change is a published invariant. Unlike
    /// [`HirFunction::accessor`] it survives monomorphisation: an edge names field
    /// indices, which a generic class's instances share.
    pub class_invariants: HashMap<TypeId, Vec<HirClassInvariant>>,
    /// Per call site (`HirNodeId`), what the caller proves about the **actuals**,
    /// over the callee's *formal interface* keys (κ0, each parameter, its
    /// length, its size) — the caller half of the interprocedural summary
    /// exchange. It carries whatever difference relations hold
    /// (`i < recv.length`, `off ≤ M`), never a fact about one of them. Sole
    /// writer `hir_analyses::relational`.
    pub call_interface_facts: HashMap<HirNodeId, Dbc>,
    /// For each class `TypeId`, every class whose `base` chain reaches it
    /// (transitively), starting with the parent itself. Codegen's exception
    /// dispatch reads `subclass_closure[Expected]` instead of recomputing the
    /// closure per catch arm. Sole writer `hir_analyses::subclass_closure::run`.
    pub subclass_closure: HashMap<TypeId, Vec<TypeId>>,
    /// Trait dispatch rows keyed by `(trait, class)`: for a class implementing
    /// `trait`, the concrete `FunctionId` per trait method, in the order of
    /// `HirTypeDef::Trait.methods`. Codegen selects the row by the receiver's
    /// runtime `__type_id` and indexes it by the call's `method_index`. Sole
    /// writer `hir_analyses::dispatch::trait_dispatch_rows`.
    ///
    /// **Not a vtable.** No table of function pointers exists in the binary and
    /// the receiver stays a plain object pointer: codegen resolves the row at
    /// compile time into a `switch` over `__type_id` whose arms are **direct**
    /// calls, which also lets `hir_analyses::may_throw` treat a trait call as a
    /// closed set of ordinary call edges.
    pub trait_dispatch_rows: HashMap<(TypeId, TypeId), Vec<FunctionId>>,
    /// Per non-generic trait, the one function that releases a `Trait` value
    /// of that trait: a `void (ptr)` body whose single `DropTraitObject` codegen
    /// lowers into the tag `switch`. Its release sites are rewritten to calls of
    /// it, so the switch is emitted once per trait instead of once per site. Sole
    /// writer `hir_passes::dispatch::shared_trait_destroy`; a compilation that did
    /// not run it (the stdlib build) has no entry and keeps the inline lowering,
    /// as does a generic trait, whose release is instantiation specific.
    pub trait_destroy_fns: HashMap<TypeId, FunctionId>,
    /// Per receiver trait and slot ([`TraitCallSlot`]), the one function that
    /// dispatches that method for every call site: a body whose single `TraitMethod` call
    /// codegen lowers into the tag `switch`. Non-applied calls are rewritten to
    /// it, so the arms exist once instead of once per site. Sole writer
    /// `hir_passes::dispatch::shared_trait_call`; a compilation that did not run
    /// it keeps the inline switch.
    pub trait_call_dispatchers: HashMap<TraitCallSlot, FunctionId>,
    /// For each trait `TypeId`, every concrete type whose runtime `__type_id`
    /// implements it (class implementers plus `trait_box_synth` value boxes),
    /// sorted by `TypeId.0`. Codegen's `x is Trait` test reads it instead of
    /// re-deriving the set from `trait_dispatch_rows` (CONV-001) — the trait-side
    /// mirror of `subclass_closure`. Sole writer `hir_analyses::trait_impl_closure`,
    /// run after `trait_box_synth`.
    pub trait_impl_closure: HashMap<TypeId, Vec<TypeId>>,
    /// The layout an author *declared*, for the types that declared one: a type
    /// whose fields are read across the FFI boundary at offsets that side
    /// computed. Nothing in a declaration reveals that, so it is declared the way
    /// an `extern "C" fn` declares that its call crosses. The other layout
    /// exclusions ([`Self::stdlib_classes`], throwables, `async fn` frames) are
    /// things the compiler knows are frozen.
    ///
    /// **Absent is the answer for every ordinary type**: free to pack. One table
    /// rather than a set per repr, so a third arrangement is a variant and an
    /// exhaustive match at every reader. Read by `field_layout` and
    /// `field_inline`; populated by `hir_builder::type_def`.
    pub layout_repr: HashMap<TypeId, LayoutRepr>,
    /// Physical slot of each field by declaration index, for every type whose
    /// fields are laid out in an order other than the declared one:
    /// `field_slots[&ty][logical]` is the field's position in the emitted struct
    /// body. Packing by descending alignment removes the padding declaration
    /// order leaves behind.
    ///
    /// A **side table keyed by type, not a field on `HirField`**: absent is the
    /// identity permutation, so an un-run analysis lays every type out as declared
    /// — never a wrong offset. Sole writer `hir_analyses::field_layout`; read only
    /// through `ProgramCodegen::phys_field_index`, the one translation point
    /// between a source field index and an LLVM slot.
    pub field_slots: HashMap<TypeId, Vec<u32>>,
    /// Fields whose class-typed child is stored **inside** its parent rather than
    /// behind a pointer, by declaration index: one allocation and a fixed offset
    /// for children that live and die with the parent (what an `own` field
    /// means). Absent *is* the pointer field, as for [`Self::field_slots`]. Sole
    /// writer `hir_analyses::field_inline`, whose gate is a list of reasons to
    /// refuse: a field left alone costs an allocation, one wrongly inlined is a
    /// dangling pointer.
    pub inline_fields: HashMap<TypeId, HashSet<u32>>,
    /// Per class `TypeId`, whether a fresh allocation needs a pre-ctor
    /// `memset(self, 0)`. `true` — the conservative value, also returned for an
    /// absent key — when the type has no ctor or its ctor does not provably
    /// initialise every field (`!ctor_inits_all`). Read by codegen's
    /// `alloc/heap.rs` at every `new T(args)`. Sole writer
    /// `hir_analyses::zero_init::run`, after `ctor_init`.
    pub requires_zero_init: HashMap<TypeId, bool>,
    /// The functions that are the `x86-64-v3` copy of a vector function, entered
    /// when the host runs that level; every other body is at the build's level
    /// ([`Self::target_tier`]). Sole writer `hir_passes::simd_multiversion`,
    /// through [`Self::set_x86_v3_copies`]; codegen reads the tier to choose the
    /// body's `target-cpu` and whether its `fma` is inline.
    pub x86_v3_copies: HashSet<FunctionId>,
    /// The functions that are the `x86-64-v4` copy of a function holding a
    /// 512-bit vector, entered when the host runs that level. Disjoint from
    /// [`Self::x86_v3_copies`]; every function here has a v3 sibling. Sole
    /// writer `hir_passes::simd_multiversion`, through
    /// [`Self::set_x86_v4_copies`]; read through [`Self::target_tier`].
    pub x86_v4_copies: HashSet<FunctionId>,
    /// `true` when the program holds vector code: a
    /// `HirCallTarget::VectorBuiltin` exists, or `hir_passes::simd_multiversion`
    /// opened a function with a CPU-level switch. Codegen's `emit_simd_init`
    /// skips the `__axle_simd_init` call (the start-up `cpuid` and atomic
    /// stores) for programs with neither. Raised through
    /// [`Self::set_uses_simd`] by `vector_builtins::make_vec_call` and by that
    /// pass; never reset.
    pub uses_simd: bool,
    /// `true` iff a `hash_key` builtin call survives in the final HIR — the
    /// condition under which codegen loads `@axle_hash_seed_lo` / `_hi`.
    ///
    /// Sole writer `hir_analyses::hash_key_usage`, a whole-program scan that runs
    /// last: a `hash_key` call also enters through generic instantiation of a
    /// stdlib container template, cloned from `stdlib_meta.bin` without crossing
    /// the AST lowerer. An unset flag on a program that hashes keys every hash
    /// against zero and drops the HashDoS resistance.
    pub uses_hash_key: bool,
    /// Whether any function allocates in the arena or registers an arena
    /// finalizer — decides whether the program entry hands the runtime the
    /// operations that move the arena globals with the running context. Sole
    /// writer `hir_analyses::arena_usage`, in the walk that stamps each function's
    /// `uses_arena`. A wrong `false` silently loses a parked context's arena; a
    /// wrong `true` costs a few small bodies and a call.
    pub uses_arena: bool,
    /// Set whenever a `throw` / `try` / `catch` block is built. Codegen's
    /// `emit_class_registry` skips the exception-class table otherwise; an
    /// uncaught native throw still aborts through `axle_unhandled_exception`,
    /// since the registry is consulted only when a catch site needs a class id.
    pub uses_exceptions: bool,
    /// `true` when the whole program provably creates **no** `Weak<T>` (no
    /// `HirExprKind::Downgrade`, no `HeapWeak` type, a `Weak`-free stdlib). Every
    /// weak count is then invariably `1`, and the last-strong drop releases
    /// through `axle_shared_dealloc` instead of the atomic `axle_shared_free`.
    /// The safe default is `false`. Sole writer `hir_analyses::shared_weak_usage`.
    pub program_weak_free: bool,
    /// `true` while compiling the stdlib itself into the embedded `stdlib.bc`.
    /// Its class layouts are frozen by this build and reproduced by every user
    /// compilation, so a per-program layout optimisation (`rtti_layout`) must be
    /// a no-op here or the two units disagree on a shared class's field offsets.
    pub is_stdlib_build: bool,
    /// The native libraries the link line owes this program: each library an
    /// `extern "C" from "lib" { … }` block named, for the declarations that
    /// survived `@target` selection, deduplicated, in first-occurrence order. A
    /// block selected away takes its library with it. Written once, through
    /// [`Self::set_link_libs`], by the `axle_sema` entry point after the pass
    /// schedule; the driver reads it and derives nothing.
    pub link_libs: Vec<String>,
    /// The SIMD capabilities sema planned this program against: the widest
    /// lane `@vectorize` was validated for, the lanes `auto_vectorize` shaped
    /// loops to, and whether a multiply-add may be fused. Codegen reads it to
    /// refuse a target that offers less, since an instruction the machine lacks
    /// is a crash at run time and not a diagnostic.
    ///
    /// The default is empty: a program no pass planned against asks nothing of
    /// its target. Written once, through [`Self::set_planned_simd`], by the
    /// sema pipeline before its first pass, so every pass and every reader sees
    /// the one value.
    pub planned_simd: SimdCapabilities,
    /// Trait impl-block method bodies lowered to free functions, one per arm
    /// and per defaulted method a block omits. Method-call resolution dispatches a trait method
    /// statically on a concrete (notably primitive) receiver through it, since a
    /// primitive has no RTTI header for the trait-switch path.
    pub impl_methods: Vec<ImplMethod>,
    /// Trait default method bodies grafted onto an implementing class that
    /// omitted the method. Each entry's `function` is a free `HirFunction`
    /// (leading param `self : HeapOwned<User(class)>`, body the lowered
    /// `default_body`); method-call resolution reads it as a fallback when a
    /// class declares no method of that name.
    pub trait_default_impls: Vec<TraitDefaultImpl>,
    /// The type arguments each class states for a trait it lists
    /// (`class Counter : Iterator<i32>`), one row per listed trait. Read through
    /// [`Self::edge_args_of`], which resolves an inherited edge along the base
    /// chain; written through [`Self::record_trait_edge_args`] by the lowering of
    /// the `:` clause and by generic instantiation. Trait conformance binds the
    /// contract's `TypeParam`s with it.
    pub trait_edge_args: Vec<TraitEdgeArgs>,
    /// `when T : Bound { … }` conditional-method templates, one per gated method
    /// on a generic class: the `TypeParam`-typed template `function` plus the
    /// gate (`param_idx`, `bound_trait_ids`). `stdlib_class::instantiate` clones
    /// the method into a `Class<Arg>` instance only when `Arg` satisfies every
    /// bound, else a call is `E0015`.
    pub class_when_methods: Vec<WhenMethod>,
    /// Primitive-to-trait coercion boxes; `trait_box_synth` materialises one
    /// `trait_dispatch_rows` row per entry. See [`TraitBoxRow`].
    pub trait_box_rows: Vec<TraitBoxRow>,
    /// FunctionIds referenced **other than as the callee of a direct call** —
    /// held in a dispatch row, captured by a `spawn` thunk, or registered as an
    /// `async` coroutine resume. They are reached through a path emitted with the
    /// C calling convention and keep `ccc`; every other `Internal` free function
    /// is `fastcc` on its definition AND every direct call site, symmetrically (a
    /// mismatch is UB). Populated by `hir_analyses::address_taken`; empty keeps
    /// every function `ccc`.
    pub address_taken: HashSet<FunctionId>,
    /// Per-analysis "has-run" flags, consulted by `assert_well_formed` in debug
    /// builds. Every stamped enum has a default that doubles as a sentinel, so
    /// without the bitmask a program reaching codegen with an analysis missing
    /// would silently consume the conservative-but-wrong default.
    pub analyses_run: AnalysesRun,
    /// The [`axle_hir_core::verdict::FieldSlot`] of every generic-collection instance whose
    /// backing array holds **owned** `string` elements — a template field `T[]`
    /// monomorphised to `string[]` (`HashMap<string, _>.keys`). Stamped by
    /// `stdlib_class::instantiate`; `synth_destructors` classifies the field as
    /// [`axle_hir_core::verdict::ArrayElementCleanup::FreeString`] so the instance destructor
    /// frees each live slot. A plain user `string[]` field is never stamped, so
    /// its possibly aliased elements are left alone.
    pub owned_string_array_fields: HashSet<axle_hir_core::verdict::FieldSlot>,
    /// Class `TypeId`s whose `Shared<T>` handle is **proven** never to cross a
    /// `spawn` boundary: never captured into a `spawn` argument or retained
    /// parameter/return, never handed to a body-less `extern "C"` function, and
    /// unreachable from any class a `spawn` touches through the field graph.
    /// Per-**class**, so aliases of one class cannot inc atomically at one site
    /// and non-atomically at another.
    ///
    /// [`axle_hir_core::verdict::RefcountAtomicity`] is stamped directly on every `RefcountInc` /
    /// `RefcountDec` node and `ArrayElementCleanup::RefcountDec` cleanup from this
    /// set (CONV-001). The set stays here for the codegen sites with **no** HIR
    /// refcount node — a bare-pointer inc/dec in a closure capture, an env-drop,
    /// `unshare` — via `ProgramCodegen::refcount_atomicity`. Empty
    /// keeps every class atomic: correct, merely unoptimised. Populated by
    /// `hir_analyses::thread_locality`.
    pub thread_local_shared_classes: HashSet<TypeId>,
    /// What the program proves about who owns the object a construction builds;
    /// see [`OwnershipProofs`].
    pub ownership_proofs: OwnershipProofs,
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::FunctionId;

    use super::*;
    use crate::program::{DeclaredKind, HirFunction};
    use crate::stmt::HirBlock;

    fn named_function(name: &str) -> HirFunction {
        HirFunction {
            name: name.to_string(),
            body: HirBlock::empty(Span::dummy()),
            ..Default::default()
        }
    }

    /// The fact tables whose empty value is the conservative answer: a consumer
    /// reading one that no pass filled drops no check and loses no release. A
    /// program that no analysis has touched must read exactly this way.
    #[test]
    fn test_default_program_holds_no_stamped_fact_in_its_conservative_tables() {
        let p = HirProgram::default();
        assert!(p.thread_local_shared_classes.is_empty());
        assert!(p.address_taken.is_empty());
        assert!(p.nonneg_values.is_empty());
        assert!(p.discharged_faults.is_empty());
        assert!(p.cold_functions.is_empty());
        assert!(p.reserved_types.is_empty());
    }

    /// The program flag whose `false` is the answer that keeps the safe path:
    /// no weak-free release.
    #[test]
    fn test_default_program_keeps_the_safe_refcount_answer() {
        let p = HirProgram::default();
        assert!(!p.program_weak_free);
    }

    /// The dedup index is a private field kept in step with `strings`. A clone that
    /// lost it would hold the same literal twice under two ids.
    #[test]
    fn test_clone_keeps_the_string_index_in_step_with_the_strings() {
        let mut p = HirProgram::new();
        let held = p.intern_string("hello".to_string());
        let mut copy = p.clone();
        assert_eq!(copy.intern_string("hello".to_string()), held);
        assert_eq!(copy.strings.len(), 1);
    }

    /// A clone is an independent program: a function pushed into it takes the next
    /// id of the copy and leaves the original's table as it was.
    #[test]
    fn test_clone_pushes_into_its_own_function_table() {
        let mut p = HirProgram::new();
        p.push_function(named_function("a"));
        let mut copy = p.clone();
        let second = copy.push_function(named_function("b"));
        assert_eq!(second, FunctionId::new(1));
        assert_eq!(copy.functions.len(), 2);
        assert_eq!(p.functions.len(), 1);
    }

    /// A reservation is still unresolved in a clone, so a rule reading the copy
    /// cannot take the reserved emptiness as the declaration's contents.
    #[test]
    fn test_clone_keeps_a_reserved_slot_unresolved() {
        let mut p = HirProgram::new();
        let id = p.reserve_type(DeclaredKind::Enum, "Later", Span::dummy());
        let copy = p.clone();
        assert!(copy.resolved_def(id).is_none());
    }
}
