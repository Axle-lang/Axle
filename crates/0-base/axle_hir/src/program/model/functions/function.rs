//! `HirFunction` — what a top-level function or method *is*: signature, body
//! and the analysis stamps codegen consumes verbatim.
//!
//! Field order is the positional bincode layout of the stdlib metadata blob:
//! reordering or adding a serialised field needs a `CURRENT_SCHEMA_VERSION` bump.
//! A stamp is written through its `set_*` door (CONV-040); the fields stay `pub`
//! only because the `..Default::default()` literals of CONV-026 need them visible.

use std::collections::{BTreeMap, HashSet};

use axle_diagnostics::Span;
use axle_hir_core::ids::{CrateId, FunctionId, LocalId, ParamId};
use axle_hir_core::naming::Visibility;
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::tables::atomics::AtomicLowering;
use axle_hir_core::tables::intrinsics::IntrinsicLowering;
use axle_hir_core::ty::{HirType, SlotWindow};
use axle_hir_core::verdict::{
    ArrayElementCleanup, CallConvention, FailureRecord, FpMode, FrameArrayDrop, FrameFieldDrop,
    Heat, HirFunctionKind, InlineHint, InlineRequest, MachineForm, PointerNullability, Reach,
    ResultAlias, Retention, SelfAbiKind, UnwindOwner, UpsertRole, ValueRelease, Wait,
};

use crate::expr::ClosureEnvLayout;
use crate::program::model::binding::{self, HirParameter};
use crate::program::HirAccessor;
use crate::stmt::HirBlock;

/// A top-level function — name, signature, body, and the locals table
/// accumulated during HIR construction.
///
/// `Default` is a free function named `""` with no parameters, no body, return
/// type [`HirType::Unit`] and every analysis flag at its conservative value;
/// fixtures override the one or two fields they care about.
///
/// Each stamp's default is the value a function built before its pass reads, so
/// the direction named on a field is the one an un-run pass leaves behind.
#[derive(Debug, Default, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirFunction {
    pub id: FunctionId,
    /// The function's name in the program's tables: qualified `Class.member` for
    /// a method — uniformly, across a user declaration, an Axle-bodied stdlib
    /// method and the synthesised stub of an FFI one (see [`axle_hir_core::naming`]) —
    /// and the source spelling for a free function, crate-qualified in a
    /// workspace. A reader that means a *member* asks for [`Self::member_name`]:
    /// a bare name compared against the whole table reads whichever function was
    /// pushed first.
    pub name: String,
    /// The crate that declared this function, so symbol mangling and name
    /// resolution can tell two crates' identically named free functions apart.
    /// [`CrateId::ROOT`] in a single-crate build and for a function built before
    /// workspace resolution.
    pub crate_id: CrateId,
    /// Free / Method / Constructor / Destructor plus class and self parameter.
    /// The class context is read from here, never recovered by re-parsing the name.
    pub kind: HirFunctionKind,
    pub params: Vec<HirParameter>,
    /// How the `self` receiver crosses the ABI — see [`axle_hir_core::verdict::SelfAbiKind`].
    ///
    /// A declared contract, not a derived fact: the pass that gives a function a
    /// receiver states the shape at that moment, so it is the bare enum rather
    /// than a [`axle_hir_core::stamp::Stamped`]. Defaults to [`axle_hir_core::verdict::SelfAbiKind::None`], the
    /// shape of a free function. `#[serde(default)]` only keeps the derive total;
    /// the blob is positional bincode and a stale one is rejected by the
    /// `CURRENT_SCHEMA_VERSION` gate.
    #[serde(default)]
    pub self_abi: SelfAbiKind,
    pub return_type: HirType,
    pub body: HirBlock,
    pub throws: Vec<HirType>,
    /// `extern "C" fn f(…) { … }` — this program **defines** the symbol and
    /// something outside it may call it.
    ///
    /// The other direction from [`Self::is_native`] (a body-less declaration
    /// resolved at link time); the two are exclusive because the presence of a
    /// body decides which. Codegen keeps the external linkage of the definition
    /// so it survives the internalisation every ordinary function undergoes.
    #[serde(default)]
    pub c_export: bool,
    /// Whether the body is compiled as a state machine. Written through
    /// [`Self::set_machine`]: `machine_clone` marks the clone it cuts, and
    /// `machine_lowering` turns that clone into a resume function. No source
    /// spelling sets it.
    pub machine: MachineForm,
    pub is_native: bool,
    /// Source-declared visibility, materialised once from the member-naming
    /// convention (`__`-prefixed simple name is `Private`) by the
    /// `HirFunctionBuilder`, so [`Self::is_private`] reads a stamped fact rather
    /// than re-parsing the name.
    ///
    /// Defaults to [`Visibility::Public`], the conservative value for
    /// `is_private`'s only use: a method wrongly seen as public keeps its bounds
    /// check, a public one wrongly seen as private would elide it unsoundly.
    #[serde(default)]
    pub visibility: Visibility,
    /// The fault-guarded accessor shape this function implements — a container's
    /// `get` / `set` / `size`, or a user type with the same shapes — recognised
    /// once by `axle_sema_passes::hir_analyses::relational`. See [`HirAccessor`] for
    /// what each variant claims and why the stamp is fresh only between its
    /// writer and its reader.
    ///
    /// Defaults to `None`: an unrecognised accessor keeps its checked call.
    ///
    /// **Never serialised.** A generic stdlib method travels as a whole
    /// `HirFunction` and is monomorphised in the consumer, which renumbers the
    /// body's nodes; a carried stamp would describe the old numbering.
    #[serde(skip)]
    pub accessor: Option<HirAccessor>,
    /// What a constructor does with the object it builds: whether a copy of
    /// its receiver outlives the construction. The escape analysis keeps a
    /// parked receiver off the stack and the arena, and the allocation lowering
    /// frees the block a raising constructor abandons only when it is
    /// contained — one verdict, so the two cannot read different answers.
    ///
    /// Stamped by `hir_passes::memory::retention` before any transform rewrites
    /// a constructor's body, through [`Self::set_receiver_retention`].
    /// Defaults to [`Retention::Unread`]: no claim, which the release reader
    /// answers with a leak on the raising path. Not serialised: the pass runs
    /// over every body of each compilation, a carried body included.
    #[serde(skip)]
    pub receiver_retention: Retention,
    /// Which argument the result names (`return self`), so a caller moving or
    /// escaping the result does so to that argument. Stamped by
    /// `hir_passes::memory::result_alias` ([`Self::set_result_alias`]);
    /// `Unread` leaves callers to their own rule. Not serialised.
    #[serde(skip)]
    pub result_alias: ResultAlias,
    /// Who releases the block an allocation obtained when this constructor
    /// raises, and which of its fields the constructor releases first: the
    /// allocation itself, or nobody, declared. A field is named by its
    /// flattened layout index. Decided by the
    /// ownership kernel from [`Self::receiver_retention`] and the field plan,
    /// and folded with each site's tier into the release its unwind edge
    /// carries (`hir_analyses::abandoned_release`, read by the allocation
    /// lowering as [`axle_hir_core::verdict::AbandonedBlockRelease`]).
    ///
    /// Stamped by `drop_insertion`'s prologue on every constructor, through
    /// [`Self::set_unwind_owner`]. `None` on any other function, and before the
    /// pass: no release, which leaks and never frees storage a copy still names.
    #[serde(skip)]
    pub unwind_owner: Option<UnwindOwner<FieldIndex>>,
    /// Whether this function's signature may carry the failure transport — see
    /// [`FailureRecord`]. Stamped by `hir_analyses::failure_record` through
    /// [`Self::set_failure_record`], from [`Self::escapes`],
    /// [`crate::program::HirProgram::address_taken`] and the function's own shape.
    ///
    /// Not serialised: it rests on those two per-compilation facts, and the pass
    /// runs over every body of each compilation, a carried body included.
    #[serde(skip)]
    pub failure_record: FailureRecord,
    /// The calling convention the definition and every direct call carry — see
    /// [`CallConvention`]. Stamped by `hir_analyses::abi::call_convention` through
    /// [`Self::set_call_convention`], from [`crate::program::HirProgram::address_taken`]
    /// and the function's own shape.
    ///
    /// Not serialised, for the reason [`Self::failure_record`] is not.
    #[serde(skip)]
    pub call_convention: CallConvention,
    /// Locals introduced in the body, addressed by `LocalId`.
    ///
    /// **Not every live `LocalId` appears here.** A `for-of` induction is bound
    /// to a phi node, not a slot, so `hir_builder` mints its id without pushing a
    /// `HirLocal` and the table has holes. `max(locals) + 1` would land on an
    /// induction and alias it; use [`Self::next_local_id`].
    pub locals: Vec<binding::HirLocal>,
    /// One past the highest `LocalId` this function has handed out, including the
    /// ids absent from `locals`. Every pass that appends to `locals` must raise
    /// it. A minter takes the max of this and `max(locals) + 1`, so the `0` a
    /// hand-built function carries is safe.
    #[serde(default)]
    pub next_local_id: u32,
    /// The locals this body proves **non-negative**: seeded from a literal-`≥ 0`
    /// initialiser (`let x = 0`, a `for x of 0..hi` induction) and never written
    /// afterwards. Stamped by `axle_sema_passes::hir_analyses::index_signedness` and
    /// read by later consumers instead of walking the body again.
    ///
    /// **A set, not a bit on [`binding::HirLocal`]:** a `for-of` induction has no
    /// `HirLocal`, and it is the case this proof is most often about. Empty is
    /// conservative; a consumer wanting a richer set unions its own proof on top.
    ///
    /// **Never serialised.** The ids are body-scoped and the body is renumbered
    /// by monomorphisation, and a `HashSet` has no stable iteration order, which
    /// would make `stdlib_meta.bin` irreproducible. `index_signedness` walks
    /// every function in every compilation, so nothing is lost.
    #[serde(skip)]
    pub nonneg_locals: HashSet<LocalId>,
    pub span: Span,
    /// Floating-point precision contract; codegen stamps the matching fast-math
    /// flag bundle on each float instruction. Defaults to [`FpMode::Contract`].
    pub fp_mode: FpMode,

    /// The classes that can leave this body, ranked
    /// ([`HirProgram::errors`](crate::program::HirProgram::errors)).
    ///
    /// Not serialised: the ranks belong to one compilation, the contract
    /// [`Self::nonneg_locals`] follows.
    ///
    /// The one carrier of the raise verdict: [`HirFunction::may_throw`] and
    /// [`crate::program::HirProgram::may_throw_for`] project it.
    #[serde(skip)]
    pub escapes: axle_hir_core::verdict::ErrorMask,
    /// `true` when this `String`-returning function hands its caller a
    /// freshly allocated buffer on every return and tail path (a concat, a
    /// native `String` shim, another owning function, a literal, or a
    /// not-reassigned local holding one). A caller binding the result then owns
    /// and frees it; on `false` the result may be borrowed and must NOT be freed.
    ///
    /// A monotone call-graph fixpoint from
    /// `axle_sema_passes::hir_analyses::returns_owned_string::compute`, read by
    /// `ffi_string_ownership` and `materialize_temps`. Defaults to `false`:
    /// before the analysis, no caller frees a value not proven owned.
    #[serde(default)]
    pub returns_owned_string: bool,
    /// `true` when every return path (and the body tail) provably yields a
    /// **freshly minted, non-aliased** owned heap object — a `new T()` the caller
    /// solely owns. A move-through return, an interior projection or a body
    /// without a visible allocation is `false`.
    ///
    /// Stamped by drop insertion from the `returns_fresh` proof it already uses
    /// for `Call`-init teardown. Codegen reads it in
    /// `optimization::attrs::return_attrs` to put `noalias` on the result slot,
    /// which miscompiles on an aliased return, so it rides the proven verdict
    /// alone. Defaults to `false`: no `noalias` is asserted.
    ///
    /// A [`axle_hir_core::stamp::Stamped`] because a wrong `true` is a miscompile with no
    /// diagnostic; readers take the value alone.
    #[serde(default)]
    pub returns_fresh_alloc: axle_hir_core::stamp::Stamped<bool>,
    /// `true` when the body contains a reachable `HirExprKind::ArenaAlloc`, so
    /// codegen emits `axle_arena_reset_to_mark` at every return, throw and
    /// unwind instead of re-walking the body per exit. Computed by
    /// `axle_sema_passes::hir_analyses::arena_usage::compute`; defaults to `false`.
    pub uses_arena: bool,

    /// Whether this body arena-allocates an object whose teardown the rewind
    /// must run — an `ArenaAlloc` carrying a stamped
    /// [`finalizer`](crate::expr::HirArenaAllocation::finalizer).
    ///
    /// Narrower than [`Self::uses_arena`] on purpose: codegen brackets a scope
    /// that answers `true` with a watermark capture and a finalizer run, and
    /// nearly every arena scope registers nothing, so gating those calls on
    /// "uses the arena" would tax every arena function. Written by the pass that
    /// writes `uses_arena`, so the two cannot drift. Wrong as `false`, a
    /// registered teardown never runs.
    pub uses_arena_finalizers: bool,
    /// `true` when every field of the owning class is unconditionally
    /// initialised at the top level of this constructor body (only meaningful
    /// for `HirFunctionKind::Constructor`). Computed by
    /// `axle_sema_passes::hir_analyses::ctor_init::run`.
    ///
    /// Codegen reads it at each `new T(args)` to skip the pre-ctor `memset`.
    /// Conservative: only top-level `self.field = value` statements count, and
    /// class hierarchies and zero-field structs stay `false`.
    pub ctor_inits_all: bool,
    /// The LLVM-side return type after target and runtime promotions — `fn main()
    /// : void` becomes `i32 main()` so the C runtime sees a well-formed entry
    /// point. One sema field rather than a rule threaded through codegen call
    /// sites.
    ///
    /// Computed by `axle_sema_passes::hir_analyses::main_signature::run`; defaults to
    /// a clone of `return_type`, which means no promotion.
    pub effective_return_type: HirType,
    /// `true` when the body ends in an implicit tail expression (`body.result`)
    /// that must be routed into a real `ret` — both `return_type` and
    /// `effective_return_type` are non-Unit. Codegen's `lower_body` chooses
    /// between the tail-return and fall-through paths on it.
    ///
    /// Computed by `axle_sema_passes::hir_analyses::tail_expr::run`, which must run
    /// **after** `main_signature`. Defaults to `false`: the fall-through path.
    pub tail_expr_returns: bool,
    /// LLVM inline hint stamped by `hir_analyses::inline_decision::run`;
    /// codegen applies the matching attribute without re-inspecting the body.
    pub inline_hint: InlineHint,
    /// The function's LLVM symbol when it is not the standard
    /// `__axle_stdlib_*` / `__axle_runtime_*` mangling. Two writers, in order:
    /// the AST→HIR builder, from `@link(symbol = "…")` (how stdlib code binds
    /// libc / libm without a Rust wrapper), then
    /// the `crate_symbols` row of a workspace build, which gives a dependency crate's
    /// function that carries none its crate-mangled symbol. Read through
    /// [`HirFunction::linked_symbol`].
    pub link_symbol: Option<String>,
    /// The part this method plays in its container's lookup-then-update, as its
    /// author declared it with `@upsert("…")` — see [`UpsertRole`]. `None` leaves
    /// a container alone for `hir_passes::upsert_idiom`; the compiler never
    /// infers a role from a method's name.
    #[serde(default)]
    pub upsert_role: Option<UpsertRole>,
    /// `Some(kind)` for a faithful libm `extern "C" fn` whose
    /// `@link(symbol = …)` maps 1:1 to an `@llvm.<op>.{f32,f64}` intrinsic and
    /// whose declared signature is that variant's float width. Codegen's call
    /// lowerer emits the intrinsic instead of a `call` into libm, so it never
    /// re-derives the choice from the symbol name (CONV-001).
    ///
    /// Stamped by `axle_sema_passes::hir_analyses::intrinsic_lowering::run` from
    /// [`IntrinsicLowering::for_symbol`] and the declared signature; `None`
    /// keeps the normal call path.
    pub intrinsic: Option<IntrinsicLowering>,
    /// `Some(kind)` for the `extern "C"` stub of a stdlib atomic-cell method
    /// (`AtomicI32.get`, …) whose body is one hardware atomic on the cell behind
    /// its handle. Codegen emits the instruction at the call site instead of a
    /// `call` into the native shim.
    ///
    /// Written through [`Self::set_atomic_lowering`] from
    /// [`AtomicLowering::for_symbol`]; `None` keeps the call path.
    pub atomic_lowering: Option<AtomicLowering>,
    /// Every coroutine-frame field this frame is the last owner of, with the
    /// release each needs. Written by machine lowering from the locals it hoisted;
    /// codegen turns it into the descriptor the runtime walks on every teardown
    /// path (completion, exception, cancel).
    ///
    /// The cancel path is why it exists: a frame torn down mid-suspend never
    /// reaches the in-body releases. On the paths that do run them the same
    /// descriptor frees nothing, because a release nulls its slot
    /// (`machine_lowering::frame::release_nulling`) and every primitive is null-safe.
    #[serde(default)]
    pub frame_drops: Vec<FrameFieldDrop>,
    /// How a resolved result this machine produced is released when a cancel
    /// discards it unawaited — the one payload `drop_insertion` never sees, since
    /// it leaves the frame through the resume's return value. Kept only when the
    /// function is proven to hand its awaiter ownership (`returns_owned_string`,
    /// `returns_fresh_alloc`, `returned_array_cleanup`, or a `Shared<T>`): an
    /// alias gets `None`, a leak rather than a second release.
    #[serde(default)]
    pub machine_result_drop: Option<ValueRelease>,
    /// `Some` when every return path hands the caller a `T[]` it alone holds:
    /// what each live slot is owed before the buffer is freed. `None` for any
    /// other return, and for an array that may be somebody else's.
    ///
    /// Read through [`Self::returned_array_release`] by the passes that release
    /// a result no `await` takes. Not persisted: `drop_insertion` stamps it on
    /// every body it reads, and a function without one proves nothing.
    #[serde(skip)]
    pub returned_array_cleanup: Option<ArrayElementCleanup>,
    /// The owned `T[]` fields of the coroutine frame, with the release the body
    /// performs on each — kept apart from [`Self::frame_drops`] because the
    /// runtime has no primitive for them: codegen emits a function per array and
    /// names it in the same descriptor.
    #[serde(default)]
    pub frame_array_drops: Vec<FrameArrayDrop>,
    /// `true` for a method of an **un-instantiated generic class template** (its
    /// class still carries `type_params` and no `type_args`) or of an *abstract
    /// instance* of one (see `HirProgram::class_is_abstract_instance`). Its body
    /// holds unsubstituted `TypeParam(i)` annotations with no LLVM mapping, and
    /// only the instantiated clones are reachable, so codegen skips the body.
    ///
    /// Computed by `axle_sema_passes::hir_analyses::template_body::run` so codegen
    /// does not re-derive it from the class shape (CONV-001).
    pub is_template_body: bool,
    /// `true` when this body was reconstructed from a precompiled generic stdlib
    /// class's carried `generic_body`. It already holds the drop-insertion,
    /// refcount and escape-promotion decisions the stdlib build made, so the
    /// mutating transforms (`hir_passes::{drop_insertion, refcount_balance,
    /// escape::promote_stack_allocations}`) must skip it or they re-insert and
    /// desync them (double free, unbalanced refcount, free of a stack pointer).
    /// Set by `stdlib_class::generic_template`, inherited by every instance
    /// clone; the instance destructor is synthesised per instance by
    /// `synth_destructors` (`sema/lowering/stdlib-generic-monomorphisation.md`).
    ///
    /// `#[serde(default)]` only keeps the derive total; the stale-blob rejection
    /// is the `CURRENT_SCHEMA_VERSION` gate in `decode_checked`.
    #[serde(default)]
    pub carried_body: bool,
    /// Generic type-parameter names of a generic free function (`fn id<T>(…)`).
    /// Non-empty marks the abstract template — skipped by codegen
    /// (`hir_analyses::template_body`) and instantiated per call; a specialised
    /// copy has it empty. Empty for ordinary functions and class methods.
    #[serde(default)]
    pub type_params: Vec<String>,
    /// `Some(layout)` when this function is a function *value* target under the
    /// uniform closure ABI: a leading opaque `ptr env` parameter (ignored when
    /// the layout is empty) with the real parameters shifted by one. Set by
    /// lambda hoisting for every non-capturing lambda so a `(params) => ret`
    /// value has one calling convention whether or not it captures. `None` for a
    /// named function, which gets an env-leading adapter at the `FnValue` site.
    ///
    /// Only [`ClosureEnvLayout::default`] (empty) is stored; the env pointer is
    /// passed null and never read.
    #[serde(default)]
    pub closure_env: Option<ClosureEnvLayout>,
    /// Statement count after `alwaysinline` callees are folded in — the size the
    /// backend works on, read by codegen to balance codegen units. A wrong value
    /// costs a worse partition, never a different program. Stamped by
    /// `hir_analyses::inline_decision`; never serialised, since the consumer
    /// runs the pass itself.
    #[serde(skip)]
    pub expanded_size: u32,
    /// Whether the returned value can be the null a zeroed `Shared<T>` slot
    /// holds: `NonNull` when every returned value is one its frame proves.
    /// Stamped by `hir_passes::local_nullability`, read through
    /// [`PointerNullability::admits_nonnull_attr`]. Not persisted, for the reason
    /// a parameter's is not.
    #[serde(skip)]
    pub return_nullability: PointerNullability,
    /// The function a heavy branch of which this body is — set by
    /// `hir_passes::branch_outline` on the function it creates, `None` on every
    /// function written in source. `inline_decision` keeps such a body out of
    /// line. Not persisted: a template or carried body is never split.
    #[serde(skip)]
    pub split_from: Option<FunctionId>,
    /// The element count of the buffer that every caller passes for an array
    /// parameter, for each parameter they agree on. Written by
    /// `hir_analyses::length::entry_counts` through
    /// [`Self::set_entry_buffer_counts`].
    ///
    /// A fact about the call, not the parameter: it holds at entry, and a body
    /// that re-binds the parameter or takes its address no longer holds it.
    /// Readers come through `axle_sema_facts::place::counts::BufferCounts`,
    /// which refuses it for such a parameter. Not persisted.
    #[serde(skip)]
    pub entry_buffer_counts: BTreeMap<ParamId, u64>,
    /// Whether the program's entry can reach this function — see [`Reach`].
    /// Stamped by `hir_passes::reach`, which drops the body of an unreached
    /// one in the same step; codegen reads it to emit a declaration instead.
    /// Not persisted: it is a fact about one program, and a template or a
    /// carried body is judged in the program that instantiates it.
    #[serde(skip)]
    pub reach: Reach,
    /// What the source declared of how often the function runs (`@heat(cold)`).
    /// `hir_analyses::cold_fn` reads it into `HirProgram::cold_functions`, and
    /// `inline_decision` keeps a cold body out of line.
    #[serde(default)]
    pub heat: Heat,
    /// What the source asked of inlining (`@inline(always)` / `@inline(never)`),
    /// read by `inline_decision` ahead of any size rule.
    #[serde(default)]
    pub inline_request: InlineRequest,
    /// Whether calling the function may park the calling task — see [`Wait`].
    ///
    /// Declared by a native (`@wait(parks)`), since nothing in the compilation
    /// sees what its Rust body waits on; carried across the stdlib metadata for
    /// every function the stdlib build found parking, since a user compilation
    /// receives those bodiless. `axle_sema_facts`' frame-suspension fact seeds from
    /// it, and answers whether a caller runs as a machine or keeps a stack.
    #[serde(default)]
    pub wait: Wait,
    /// What a call to this function may write in memory its caller can see,
    /// transitively — see [`axle_hir_core::verdict::CalleeWrites`]. Written through
    /// [`Self::set_writes_when_called`] by `hir_analyses::callee_writes` alone.
    ///
    /// Not serialised: a summary is proved against one compilation's bodies,
    /// the contract [`Self::escapes`] follows. The `Anything` default is what
    /// every reader falls back to.
    #[serde(skip)]
    pub writes_when_called: axle_hir_core::verdict::CalleeWrites,
    /// Whether this function is the shared release of a trait's objects — see
    /// [`axle_hir_core::verdict::TraitReleaseBody`]. Written through
    /// [`Self::set_trait_release_body`] by `hir_passes::dispatch::shared_trait_destroy`
    /// alone, on the function it synthesises.
    ///
    /// Not serialised: the transform does not run when the stdlib is compiled,
    /// so no carried body is a dispatcher.
    #[serde(skip)]
    pub trait_release_body: axle_hir_core::verdict::TraitReleaseBody,
    /// Whether the declaration may claim `nonnull` and `noundef` on the returned
    /// pointer — see [`axle_hir_core::verdict::ReturnPointerClaim`]. Written through
    /// [`Self::set_return_pointer_claim`] by `hir_analyses::return_pointer_claim`
    /// alone, once the exception set and the effective return type have settled.
    ///
    /// Not serialised: it is concluded from facts that are themselves
    /// per-compilation.
    #[serde(skip)]
    pub return_pointer_claim: axle_hir_core::verdict::ReturnPointerClaim,
    /// The window every value this function returns lies in, when it declares a
    /// bounded integer result and nothing lets a value out unchecked: each
    /// `return` and the tail of the body store through the window check. Codegen
    /// lowers it to LLVM `range` on the return slot. Written through
    /// [`Self::set_result_window`] by `hir_analyses::window_claims` alone.
    ///
    /// `None` states nothing. Not serialised: it is concluded from per-compilation
    /// facts (the exception set, the address-taken set).
    #[serde(skip)]
    pub result_window: Option<SlotWindow>,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Encodes and decodes through the metadata blob's codec, the path a carried
    /// stdlib body takes into a user compilation.
    fn metadata_round_trip(f: &HirFunction) -> HirFunction {
        let cfg = bincode::config::standard();
        let bytes = bincode::serde::encode_to_vec(f, cfg).expect("encode");
        let (back, _): (HirFunction, usize) =
            bincode::serde::decode_from_slice(&bytes, cfg).expect("decode");
        back
    }

    /// Any statement count the analysis could stamp; it only has to differ from
    /// the default for the round trip to prove something.
    const EXPANDED_SIZE_FIXTURE: u32 = 7;

    #[test]
    fn test_default_function_is_a_unit_free_function_with_no_receiver() {
        let f = HirFunction::default();
        assert!(matches!(f.kind, HirFunctionKind::Free));
        assert_eq!(f.return_type, HirType::Unit);
        assert_eq!(f.effective_return_type, HirType::Unit);
        assert_eq!(f.self_abi, SelfAbiKind::None);
        assert!(f.params.is_empty());
        assert_eq!(f.fp_mode, FpMode::Contract);
    }

    /// An un-run analysis asserts no return-value property. A `noalias` on a result
    /// the caller does not solely own is a miscompile, so every such stamp starts
    /// false.
    #[test]
    fn test_default_function_asserts_no_fresh_allocation_and_no_string_ownership() {
        let f = HirFunction::default();
        assert!(!f.returns_fresh_alloc.value);
        assert!(!f.returns_owned_string);
        assert!(!f.ctor_inits_all);
    }

    /// The nonnegative-local set is body-scoped and has no stable iteration order,
    /// so the blob must not carry it. A decoded body starts with nothing proven.
    #[test]
    fn test_nonneg_locals_are_not_carried_by_the_metadata_blob() {
        let mut f = HirFunction::default();
        f.nonneg_locals.insert(LocalId::new(3));
        assert!(metadata_round_trip(&f).nonneg_locals.is_empty());
    }

    /// The statement count is a size the consumer re-derives by running the pass
    /// itself, so the blob drops it and a decoded function reads zero.
    #[test]
    fn test_expanded_size_is_not_carried_by_the_metadata_blob() {
        let f = HirFunction {
            expanded_size: EXPANDED_SIZE_FIXTURE,
            ..Default::default()
        };
        assert_eq!(metadata_round_trip(&f).expanded_size, 0);
    }

    /// A split origin names a function of the compilation that made it. Carried into
    /// another compilation it would name an id that means something else there.
    #[test]
    fn test_split_from_is_not_carried_by_the_metadata_blob() {
        let f = HirFunction {
            split_from: Some(FunctionId::new(4)),
            ..Default::default()
        };
        assert_eq!(metadata_round_trip(&f).split_from, None);
    }

    /// The source's heat and wait declarations are serialised. A carried body that
    /// lost them would be inlined into a hot path or lose its parking verdict.
    #[test]
    fn test_heat_and_wait_survive_the_metadata_blob() {
        let f = HirFunction {
            heat: Heat::Cold,
            wait: Wait::Parks,
            ..Default::default()
        };
        let back = metadata_round_trip(&f);
        assert_eq!(back.heat, Heat::Cold);
        assert_eq!(back.wait, Wait::Parks);
    }

    #[test]
    fn test_link_symbol_survives_the_metadata_blob() {
        let f = HirFunction {
            link_symbol: Some("axle_panic_msg".to_string()),
            ..Default::default()
        };
        assert_eq!(
            metadata_round_trip(&f).link_symbol.as_deref(),
            Some("axle_panic_msg")
        );
    }
}
