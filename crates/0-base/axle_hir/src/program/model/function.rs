//! `HirFunction`, `HirFunctionKind`, `FpMode`, `InlineHint`, plus
//! the lambda body container. These describe what a top-level
//! function (or lambda) *is*: signature, body, FP precision contract,
//! analysis-result stamps that codegen consumes verbatim.

use std::collections::HashSet;

use axle_common::abi::fn_name;
use axle_common::OwnershipKind;
use axle_diagnostics::Span;

use super::async_drop::{AsyncDropKind, AsyncFrameArrayDrop, AsyncFrameDrop};
use super::binding::{self, HirParameter, UpsertRole};
use crate::expr::ClosureEnvLayout;
use crate::ids::{CrateId, FunctionId, LambdaId, LocalId, ParamId, TypeId};
use crate::naming;
use crate::program::HirAccessor;
use crate::stdlib_metadata::Visibility;
use crate::stmt::HirBlock;
use crate::tables::atomics::AtomicLowering;
use crate::tables::intrinsics::IntrinsicLowering;
use crate::ty::HirType;
use crate::verdict::PointerNullability;
use crate::verdict::SelfAbiKind;

/// Floating-point precision contract for a [`HirFunction`].
///
/// Maps directly to LLVM's fast-math flag bundle. `Contract` is the
/// default — it permits fused multiply-add (`fma`) without any of
/// the reassociation / nan / inf / signed-zero relaxations that
/// would change observable arithmetic for code that already
/// behaves well. `Strict` disables every relaxation; `Fast` enables
/// all of them.
///
/// The source picks one with `@float(fast)`, `@float(strict)` or
/// `@float(contract)` — the words are [`super::AnnotationValue`]'s.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum FpMode {
    /// All relaxations off — every FP op behaves like clang `-O0`
    /// without `-ffast-math`. Safe for hash / crypto code.
    Strict,
    /// `contract` only — permits `fma` fusion but nothing else.
    /// Default for every Axle function.
    #[default]
    Contract,
    /// Full IEEE relaxations (`fast` = `nnan`/`ninf`/`nsz`/
    /// `arcp`/`contract`/`afn`/`reassoc`). Safe for code that
    /// doesn't care about NaNs / signed zeros / reassociation.
    Fast,
}

/// What a `HirFunction` represents at the call/declaration site.
///
/// This enum lets codegen avoid *parsing* the function name
/// (`Class::method` / `Class::__ctor`) to recover the containing class
/// — and avoids re-deriving `current_self` from the parameter list.
/// The `self_param` for methods, constructors, and destructors lives
/// directly on the kind.
///
/// `Free` is the dominant case (any top-level `fn` without an
/// enclosing class).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum HirFunctionKind {
    /// Top-level free function. No enclosing class, no implicit `self`.
    #[default]
    Free,
    /// Class method — `class.method(args)` lowering. `class` is the
    /// owning type id; `self_param` is the `ParamId` of the implicit
    /// `self` (always param 0 in current sema, but the field is
    /// authoritative — codegen reads it instead of guessing).
    Method { class: TypeId, self_param: ParamId },
    /// Class **static** method — declared `static fn …` inside a
    /// class body. Lives in the class namespace (resolved through
    /// `ClassName.method(args)`) but takes no implicit `self`: the
    /// receiver is **not** synthesised at the call site, and the
    /// FFI signature has no extra leading `ptr` parameter. The
    /// owning `class` stays so existing helpers
    /// (`HirFunctionKind::class()`, method-table lookup, codegen
    /// dispatch) can still group static methods with their class.
    StaticMethod { class: TypeId },
    /// Class constructor — emits `_new(args) -> heap-owned class`.
    Constructor { class: TypeId, self_param: ParamId },
    /// Class destructor — runs at refcount → 0.
    Destructor { class: TypeId, self_param: ParamId },
}

impl HirFunctionKind {
    /// `Some(class)` when the function lives inside a class
    /// (Method / StaticMethod / Constructor / Destructor); `None`
    /// for a free fn.
    pub fn class(self) -> Option<TypeId> {
        match self {
            HirFunctionKind::Free => None,
            HirFunctionKind::Method { class, .. }
            | HirFunctionKind::StaticMethod { class }
            | HirFunctionKind::Constructor { class, .. }
            | HirFunctionKind::Destructor { class, .. } => Some(class),
        }
    }

    /// `Some(self_param)` for instance methods / ctors / dtors;
    /// `None` for free fns **and** for static methods (no
    /// implicit receiver).
    pub fn self_param(self) -> Option<ParamId> {
        match self {
            HirFunctionKind::Free | HirFunctionKind::StaticMethod { .. } => None,
            HirFunctionKind::Method { self_param, .. }
            | HirFunctionKind::Constructor { self_param, .. }
            | HirFunctionKind::Destructor { self_param, .. } => Some(self_param),
        }
    }

    /// `true` if this kind is specifically a `static fn` declared
    /// inside a class body — i.e. a class-scoped function that
    /// takes no implicit `self`. Method-call dispatch in sema
    /// reads this to decide whether to synthesise a receiver
    /// before emitting the call.
    ///
    /// Distinct from "has no `self_param`" because [`Free`] also
    /// has no self but isn't a class method — stdlib free-fn
    /// synthesis (`native_fn::synthesise_native_fn`, `free_function::synthesize`)
    /// keeps `Free` for class methods whose kind metadata is not
    /// preserved through serialization, and those still need the
    /// receiver injected at the call site.
    pub fn is_static_method(self) -> bool {
        matches!(self, HirFunctionKind::StaticMethod { .. })
    }
}

/// A top-level function — name, signature, body, and the locals
/// table accumulated during HIR construction.
///
/// `Default` produces a free function named `""` with no params,
/// no body, return type [`HirType::Unit`], and every analysis flag
/// (`may_throw`, `uses_arena`, `ctor_inits_all`) at its conservative
/// false. Test fixtures use `..Default::default()` to override the
/// one or two fields they care about; production builders go
/// through [`super::super::HirFunctionKind`] via the sema
/// `HirFunctionBuilder` so the kind/self-param invariants stay
/// tight.
#[derive(Debug, Default, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirFunction {
    pub id: FunctionId,
    /// The function's name in the program's tables: qualified `Class.member` for
    /// a method — uniformly, across a user declaration, an Axle-bodied stdlib
    /// method and the synthesised stub of an FFI one (see [`crate::naming`]) —
    /// and the source spelling for a free function, crate-qualified in a
    /// workspace. Call resolution and the tools read it as the key, and a
    /// renderer prints it as it stands. A reader that means a *member* asks for
    /// [`Self::member_name`], and a scan narrows by [`FunctionId`], `is_native`
    /// or that accessor: a bare name compared against the whole table reads
    /// whichever function was pushed first.
    pub name: String,
    /// Which crate this function was declared in. [`CrateId::ROOT`] in a
    /// single-crate build; stamped per-member during workspace
    /// resolution so the symbol-mangling and name-resolution layers can
    /// distinguish two crates' identically-named free functions.
    /// Defaults to [`CrateId::ROOT`] — a function built before workspace
    /// resolution belongs to the entry crate.
    pub crate_id: CrateId,
    /// Free / Method / Constructor / Destructor + class & self param.
    /// The class context is read from here, never recovered by re-parsing the
    /// function name.
    pub kind: HirFunctionKind,
    pub params: Vec<HirParameter>,
    /// How the `self` receiver crosses the ABI — see [`crate::SelfAbiKind`].
    ///
    /// A declared contract, not a derived fact: the pass that gives a function
    /// a receiver states which shape at the moment it does so, and the pass
    /// that synthesises a native handle-class constructor knows by construction
    /// that its FFI shim allocates the handle rather than receiving one. It
    /// therefore carries the bare enum rather than a [`crate::Stamped`] — there
    /// is no analysis whose rule a reader would want named, and no proof a later
    /// transformation could invalidate.
    ///
    /// Defaults to [`crate::SelfAbiKind::None`], the shape of a free function,
    /// which is what a `HirFunction` built without a receiver is.
    /// `#[serde(default)]` only keeps the derive total; the metadata blob is
    /// positional bincode, so a blob predating the field is rejected wholesale
    /// by the `CURRENT_SCHEMA_VERSION` gate rather than read against this
    /// default.
    #[serde(default)]
    pub self_abi: SelfAbiKind,
    pub return_type: HirType,
    pub body: HirBlock,
    pub throws: Vec<HirType>,
    /// `extern "C" fn f(…) { … }` — this program **defines** the symbol and
    /// something outside it may call it.
    ///
    /// Distinct from [`Self::is_native`], which is the other direction: a
    /// body-less declaration whose symbol is resolved at link time. The two
    /// are mutually exclusive by construction — the presence of a body
    /// decides which, at the parser — and codegen reads this one to keep
    /// the definition's external linkage, so it survives the
    /// internalisation every ordinary function undergoes.
    #[serde(default)]
    pub c_export: bool,
    pub is_async: bool,
    pub is_native: bool,
    /// Source-declared visibility, materialised from the member-naming
    /// convention (`__`-prefixed simple name ⇒ `Private`, else `Public`)
    /// at build time by the `HirFunctionBuilder`, mirroring
    /// [`super::type_def::HirField::visibility`]. Read by [`Self::is_private`]
    /// so an analysis reasoning about call-site enumeration (the relational
    /// positivity / grow-precondition discharges) consumes a stamped HIR
    /// fact instead of re-parsing the name — one derivation, one field.
    ///
    /// Defaults to [`Visibility::Public`] (the `#[default]`), the
    /// **conservative** value for `is_private`'s only use: a method wrongly
    /// seen as public just keeps its bounds check (a missed elision), while a
    /// public method wrongly seen as private would elide unsoundly. A
    /// `HirFunction` built before the stamp (test fixture, synthesised ctor /
    /// dtor / lambda) is therefore treated as public.
    #[serde(default)]
    pub visibility: Visibility,
    /// The fault-guarded accessor shape this function implements — a container's
    /// `get` / `set` / `size`, or a user type with the same shapes — recognised
    /// once by `axle_sema::hir_analyses::relational` and read instead of
    /// re-walking the body. See [`HirAccessor`] for what each variant claims and
    /// why the stamp is only fresh between its writer and its reader.
    ///
    /// Defaults to `None`, the conservative value: an unrecognised accessor
    /// keeps its checked call, while a wrongly-stamped one would elide a real
    /// bounds check. A `HirFunction` built before the pass ran therefore looks
    /// like an ordinary function.
    ///
    /// **Never serialised.** A generic stdlib method travels to a user
    /// compilation through `stdlib_metadata` as a whole `HirFunction`, and is
    /// monomorphised there — which renumbers the body's nodes. The payloads here
    /// are clones of that body, so a carried stamp would describe the numbering
    /// the body had before the move. It is cheaper and safer to recognise the
    /// shape again in the compilation that consumes it, so `skip` makes carrying
    /// it impossible rather than merely discouraged.
    #[serde(skip)]
    pub accessor: Option<HirAccessor>,
    /// Locals introduced in the body, addressed by `LocalId`.
    ///
    /// **Not every live `LocalId` appears here.** A `for-of` induction is
    /// bound to a phi node, not to a slot, so `hir_builder` mints its id
    /// without pushing a `HirLocal` — the table has holes. Deriving a
    /// fresh id from `max(locals) + 1` therefore lands on an induction and
    /// aliases it; use [`Self::next_local_id`] instead.
    pub locals: Vec<binding::HirLocal>,
    /// One past the highest `LocalId` this function has ever handed out,
    /// including the ids absent from `locals` (the `for-of` inductions).
    /// Carried forward from the lowering counter rather than recomputed,
    /// so a pass minting a temporary can never collide with a live
    /// induction. Every pass that appends to `locals` must raise it.
    ///
    /// Defaults to `0` for a hand-built `HirFunction`; a minter takes the
    /// max of this and `max(locals) + 1`, so a stale zero is safe.
    #[serde(default)]
    pub next_local_id: u32,
    /// The locals this body proves **non-negative**: seeded from a literal-`≥ 0`
    /// initialiser (a `let x = 0`, a `for x of 0..hi` induction) and never
    /// written afterwards. Stamped by
    /// `axle_sema::hir_analyses::index_signedness`, the pass that already
    /// computes the set, and read by every later consumer instead of walking the
    /// body again — the alternative `bounds_redundancy`,
    /// `hir_passes::strength_reduce` and the relational engine would each take
    /// is a full recomputation.
    ///
    /// **A set, not a bit on [`binding::HirLocal`].** A `for-of` induction has no
    /// `HirLocal` entry at all (see [`Self::locals`] — the table has holes), so a
    /// per-binding flag could not carry the very inductions this proof is most
    /// often about.
    ///
    /// Defaults to empty, which is the conservative value: an absent id means
    /// "not proven", so an un-run pass costs an optimisation and never a bound.
    /// A consumer wanting a *richer* set still unions its own proof on top — the
    /// relational engine does exactly that.
    ///
    /// **Never serialised**, for two independent reasons. The ids are
    /// body-scoped, and a generic stdlib method travels through
    /// `stdlib_metadata` to be monomorphised in the consuming compilation, so a
    /// carried set would name a numbering that body no longer has. And a
    /// `HashSet` has no stable iteration order, so encoding one makes
    /// `stdlib_meta.bin` differ between two encodings of the same value — the
    /// blob is a build artefact that must be reproducible. Neither costs
    /// anything: `index_signedness` walks every function in *every* compilation,
    /// so the stamp is always re-established where it is read.
    #[serde(skip)]
    pub nonneg_locals: HashSet<LocalId>,
    pub span: Span,
    /// Floating-point precision contract.
    /// Defaults to [`FpMode::Contract`] when no annotation is
    /// present. Codegen reads this when emitting `build_float_*`
    /// to stamp the matching LLVM fast-math flag bundle on each
    /// instruction.
    pub fp_mode: FpMode,
    /// `true` when this function's body **may** propagate an
    /// exception to its caller — direct `throw`, a non-empty `! E`
    /// error set, or a transitive call to another may-throwing
    /// function. `may_throw::compute` writes this node mirror and the
    /// program-wide [`super::HirProgram::may_throw`] set in one loop, so
    /// a reader holding either answers the same question.
    ///
    /// Defaults to `false`, the direction that does **not** protect: a
    /// reader consults the flag to drop the per-call exception poll, so
    /// a function read before the analysis ran is taken as unable to
    /// throw. The analysis's line-0 position, and the taint every
    /// function receives when the call graph fails to resolve, are what
    /// keep that window closed.
    ///
    /// Written through [`HirFunction::set_may_throw`] alone (CONV-040). The
    /// field stays `pub` for the `..Default::default()` construction CONV-026
    /// mandates — Rust has no private-readonly — so the door, not visibility,
    /// confines the write; a read stays bare.
    #[serde(default)]
    pub may_throw: bool,

    /// The classes that can leave this body, ranked
    /// ([`HirProgram::errors`](crate::HirProgram::errors)).
    ///
    /// Not serialised: the ranks belong to one compilation, and a body carried
    /// in the stdlib metadata was numbered by the build that saw it — the
    /// contract [`Self::nonneg_locals`] follows.
    #[serde(skip)]
    pub escapes: crate::ErrorMask,
    /// `true` when this `String`-returning function transfers ownership
    /// of a freshly-allocated buffer to its caller — every `return` /
    /// tail path yields an *owning producer* (a `StringConcat`, a native
    /// `String` shim call, a call to another `returns_owned_string`
    /// function, a string literal, or a not-reassigned local that itself
    /// holds an owning producer). When `true`, a caller binding the result
    /// (`let s = f(...)`) owns the buffer and must free it; when `false`
    /// the function may return a borrowed string (a parameter / shared
    /// reference) and the caller must NOT free.
    ///
    /// Populated by
    /// [`axle_sema::hir_analyses::returns_owned_string::compute`] as a
    /// monotone call-graph fixpoint. Read by `ffi_string_ownership`
    /// (to flag a local bound to `f(...)`) and by `materialize_temps`
    /// (to hoist such a call out of a concat). Defaults to `false` — a
    /// fresh `HirFunction` before the analysis ran is conservatively
    /// non-owning, so no caller frees a value the analysis hasn't proven
    /// owned.
    #[serde(default)]
    pub returns_owned_string: bool,
    /// `true` when every return path (and the body tail) provably yields a
    /// **freshly-minted, non-aliased** owned heap object — a `new T()` the
    /// caller now solely owns. A move-through return (`return p;`), an
    /// interior projection (`return self.field;`), or any body without a
    /// visible allocation classifies `false`, so the returned pointer is
    /// never assumed unique when it might alias the caller's own storage.
    ///
    /// Populated by
    /// `axle_sema`'s drop insertion from the same
    /// `returns_fresh` freshness proof it uses to decide `Call`-init
    /// ownership teardown — one proof, two readers. Codegen reads it in
    /// `optimization::attrs::return_attrs` to stamp return-position
    /// `noalias` (the malloc-style contract) on the function's result
    /// slot; a wrong stamp on an aliased return would miscompile, so the
    /// flag rides the proven-fresh verdict and nothing weaker.
    ///
    /// Defaults to `false` — a fresh `HirFunction` built before the pass
    /// ran is conservatively non-fresh, so no `noalias` is asserted.
    ///
    /// Carried as a [`crate::Stamped`] because a wrong `true` is a miscompile
    /// with no diagnostic: answering one means naming the pass that concluded
    /// it and the rule it concluded from. Every reader takes the value alone;
    /// the stamp is what the function-level fingerprint distinguishes and what
    /// a dump renders.
    #[serde(default)]
    pub returns_fresh_alloc: crate::Stamped<bool>,
    /// `true` when this function's body contains a reachable
    /// `HirExprKind::ArenaAlloc`. Computed by
    /// [`axle_sema::hir_analyses::arena_usage::compute`]
    /// once `lower_declarations` and the post-check transforms have
    /// settled the HIR shape. Codegen consults the field at every
    /// return / throw / unwind to decide whether to emit the
    /// `axle_arena_reset_to_mark` runtime call (paired with the
    /// `axle_arena_mark` snapshot in the entry block) — without this,
    /// every exit path would re-walk the body, an O(N×k) waste
    /// replicated across the lowering of each fn.
    ///
    /// Defaults to `false` — a fresh `HirFunction` constructed
    /// before the analysis ran is conservatively arena-free; readers
    /// that depend on this must run the analysis first (the
    /// hir-builder pipeline does so by default).
    pub uses_arena: bool,

    /// Whether this body arena-allocates an object whose teardown the rewind
    /// must run — an `ArenaAlloc` carrying a stamped
    /// [`finalizer`](crate::HirArenaAllocation::finalizer).
    ///
    /// A **narrower** question than [`Self::uses_arena`], and narrower on
    /// purpose. Codegen brackets a scope that answers `true` with two calls:
    /// one to capture the registration watermark at the mark, one to run what
    /// the scope registered before the rewind. Nearly every arena scope holds
    /// plain data and registers nothing, so gating those calls on
    /// "uses the arena" would put both in every arena function in the program
    /// to serve the few that need them — and the arena's whole claim is that
    /// reclaiming costs O(chunks), not O(objects).
    ///
    /// Defaults to `false`, which emits neither call. Wrong that way a
    /// registered teardown never runs; the flag is written by the same pass
    /// that writes `uses_arena`, over the same body, so the two cannot drift.
    pub uses_arena_finalizers: bool,
    /// `true` when every field of the owning class is unconditionally
    /// initialised at the top level of this constructor body. Only
    /// meaningful for `HirFunctionKind::Constructor`; left `false`
    /// for other kinds. Computed by
    /// [`axle_sema::hir_analyses::ctor_init::run`].
    ///
    /// Codegen reads the flag at every `new T(args)` site to decide
    /// whether the pre-ctor `memset(self, 0)` can be skipped — saves
    /// a memset per heap allocation when the ctor is provably
    /// total. Conservative: only top-level `self.field = value`
    /// statements count (no `if cond { self.x = 1 }` paths). Class
    /// hierarchies (any `base` set) and zero-field structs always
    /// stay `false`.
    pub ctor_inits_all: bool,
    /// Materialised LLVM-side return type, after target / runtime
    /// promotions. Today the only promotion is `fn main() : void`
    /// → `i32 main()` so the C runtime sees a well-formed entry
    /// point; future targets (WASM, freestanding, …) may want
    /// different rules and they're easier to centralise on a
    /// single sema field than to thread through codegen call sites.
    ///
    /// Computed by
    /// [`axle_sema::hir_analyses::main_signature::run`]
    /// once the function table is settled. Defaults to a clone of
    /// `return_type` (no promotion) — the analysis overrides the
    /// `main` slot when it runs.
    pub effective_return_type: HirType,
    /// `true` when the body ends in an implicit tail expression
    /// (`body.result`) whose value must be routed into a real `ret`
    /// — i.e. both the declared `return_type` and the promoted
    /// `effective_return_type` are non-Unit. Codegen's `lower_body`
    /// reads this to decide between the tail-return path and the
    /// fall-through default-return path, instead of re-deriving the
    /// shape from `body.result` + the two return types.
    ///
    /// Computed by
    /// [`axle_sema::hir_analyses::tail_expr::run`], which must run
    /// **after** `main_signature` (it reads `effective_return_type`).
    /// Defaults to `false` — a fresh `HirFunction` built before the
    /// analysis ran routes its tail through the fall-through path,
    /// matching the pre-analysis conservative behaviour.
    pub tail_expr_returns: bool,
    /// LLVM inline hint stamped by sema's
    /// `hir_analyses::inline_decision::run`. Codegen applies the
    /// matching attribute (`alwaysinline` / `inlinehint`) without
    /// re-inspecting the body.
    pub inline_hint: InlineHint,
    /// The function's LLVM symbol when it is not the standard
    /// `__axle_stdlib_*` / `__axle_runtime_*` mangling. Two writers, in this
    /// order: the AST→HIR builder, from a `@link(symbol = "…")` — the
    /// mechanism that lets stdlib code bind libc / libm directly, without a
    /// Rust wrapper — and `pipeline::front::stamp_crate_symbols`, which gives
    /// a dependency crate's function that carries none its crate-mangled
    /// symbol. Read through [`HirFunction::linked_symbol`].
    pub link_symbol: Option<String>,
    /// The part this method plays in its container's lookup-then-update, as
    /// its author declared it with `@upsert("…")` — see [`UpsertRole`].
    ///
    /// `None` for every function that declared nothing, which is nearly all of
    /// them, and `None` is what makes `hir_passes::upsert_idiom` leave a
    /// container alone. The compiler never infers a role from a method's name.
    #[serde(default)]
    pub upsert_role: Option<UpsertRole>,
    /// `Some(kind)` when this is a faithful libm `extern "C" fn` whose
    /// `@link(symbol = …)` maps 1:1 to an `@llvm.<op>.f64` intrinsic
    /// (`sqrt` / `fabs` / `floor` / `ceil` / `trunc`). Codegen's
    /// function-call lowerer reads this off the resolved callee and
    /// emits the intrinsic on the single `f64` argument instead of a
    /// `call @<sym>` into libm — the "sema decides, codegen reads"
    /// contract (CONV-001), so codegen never re-derives the choice
    /// from the symbol name.
    ///
    /// Stamped by [`axle_sema::hir_analyses::intrinsic_lowering::run`]
    /// from [`IntrinsicLowering::for_symbol`]. Defaults to `None` —
    /// a function with no `@link(symbol = …)`, or one whose symbol is not a
    /// whitelisted faithful operation, lowers through the normal call
    /// path.
    pub intrinsic: Option<IntrinsicLowering>,
    /// `Some(kind)` when this is the `extern "C"` stub of a stdlib atomic-cell
    /// method (`AtomicI32.get`, `AtomicI64.compareAndSet`, …) whose body is one
    /// hardware atomic on the cell behind its handle. Codegen's call lowerer
    /// reads it off the resolved callee and emits the instruction at the call
    /// site instead of a `call` into the native shim.
    ///
    /// Written through [`Self::set_atomic_lowering`] by
    /// `hir_analyses::atomic_lowering` from [`AtomicLowering::for_symbol`].
    /// Defaults to `None`: any other function keeps the call path.
    pub atomic_lowering: Option<AtomicLowering>,
    /// `Some(frame TypeId)` once the async-lowering transform rewrote
    /// this function's body into a coroutine state machine: its sole
    /// parameter is the heap frame pointer and its LLVM signature is
    /// `i64 (ptr)` (via [`Self::effective_return_type`] = `I64`).
    /// `is_async` records the surface fact; `async_frame.is_some()`
    /// is the "this body IS a machine" fact codegen dispatches on.
    /// Defaults to `None`.
    pub async_frame: Option<TypeId>,
    /// Every coroutine-frame field this frame is the last owner of, with the
    /// release each needs. Written by async lowering from the locals it
    /// hoisted; read by codegen, which turns it into the descriptor the
    /// runtime walks on every teardown path (completion / exception / cancel).
    /// Empty for sync functions and for async fns owning nothing.
    ///
    /// The cancel path is why it exists: a frame torn down mid-suspend never
    /// reaches the in-body releases. On the paths that do run them the same
    /// descriptor frees nothing, because a release nulls its slot
    /// (`async_lowering::release_nulling`) and every primitive is null-safe.
    #[serde(default)]
    pub async_frame_drops: Vec<AsyncFrameDrop>,
    /// How a resolved result this machine produced is released when a cancel
    /// discards it unawaited — the one payload `drop_insertion` never sees, since
    /// it leaves the frame through the resume's return value. Written by async
    /// lowering from the logical `return_type`; read by codegen at every
    /// `axle_coro_create` of this machine. Kept only when the function is proven
    /// to hand its awaiter ownership (`returns_owned_string`,
    /// `returns_fresh_alloc`, or a `Shared<T>`): an alias gets `None`, a leak
    /// rather than a second release. `None` for sync functions and for a result
    /// with nothing to release.
    #[serde(default)]
    pub async_result_drop: Option<AsyncDropKind>,
    /// The owned `T[]` fields of the coroutine frame, with the release the body
    /// performs on each — the arrays of [`Self::async_frame_drops`]' fact, kept
    /// apart because the runtime has no primitive for them: codegen emits a
    /// function per array and names it in the same descriptor. Written by async
    /// lowering; empty for sync functions and for async fns owning no array.
    #[serde(default)]
    pub async_array_drops: Vec<AsyncFrameArrayDrop>,
    /// `true` when this function is a method (instance / static / ctor /
    /// dtor) of an **un-instantiated generic class template** — its owning
    /// class still carries `type_params` and no `type_args` — or of an
    /// *abstract instance* of one (`Wrapper<T>` named inside `Box<T>`, see
    /// `HirProgram::class_is_abstract_instance`). Such a body
    /// holds unsubstituted `TypeParam(i)` annotations that have no LLVM
    /// mapping; sema's instantiation has already cloned a fully-substituted
    /// instance per `Class<T1,…>` site, and only the instance is reachable.
    ///
    /// Codegen reads this flag at pass 3 to skip body emission, instead of
    /// re-deriving the "is this a generic template?" fact from the class's
    /// `type_params` / `type_args` shape — keeping the shape decision in
    /// sema (CONV-001).
    ///
    /// Computed by [`axle_sema::hir_analyses::template_body::run`]. Defaults
    /// to `false` — a fresh `HirFunction` (free fn, or a fully-instantiated
    /// clone) is emitted normally.
    pub is_template_body: bool,
    /// `true` when this body was reconstructed from a precompiled generic
    /// stdlib class's carried `generic_body`. Such a body already holds the
    /// ownership-cleanup (drop-insertion), refcount, and escape-promotion
    /// decisions the stdlib build made, type-substituted per instance — so
    /// the mutating transforms (`hir_passes::{drop_insertion,
    /// refcount_balance, escape::promote_stack_allocations}`) must skip it, or
    /// they would re-insert / desync those statements (double free, unbalanced
    /// refcount, stack-pointer free). Set by `stdlib_class::generic_template`,
    /// inherited by every instance clone. The instance's destructor is not
    /// carried — `synth_dtor` synthesises it per instance from the concrete
    /// fields (`sema/lowering/stdlib-generic-monomorphisation.md`).
    /// Defaults to `false`. `#[serde(default)]` only keeps the derive total
    /// (a value built without this field still constructs); it is not a
    /// wire-compatibility mechanism. The metadata blob carrying this
    /// `HirFunction` is bincode-encoded (positional, not self-describing),
    /// so a blob predating the field is rejected wholesale by the
    /// `CURRENT_SCHEMA_VERSION` gate in `decode_checked`, never silently
    /// decoded against this default.
    #[serde(default)]
    pub carried_body: bool,
    /// Generic type-parameter names of a generic free function (`fn id<T>(…)`).
    /// Non-empty marks the abstract template — skipped by codegen
    /// (`hir_analyses::template_body`) and instantiated per call; a specialised
    /// copy has it empty. Empty for ordinary functions and class methods.
    #[serde(default)]
    pub type_params: Vec<String>,
    /// `Some(layout)` when this function is a function *value* target
    /// under the uniform closure ABI: its LLVM signature takes a leading
    /// opaque `ptr env` parameter (parameter 0, ignored when the layout
    /// is empty) and the real user parameters follow shifted by one.
    /// Set by the lambda-hoisting pass for every non-capturing lambda so
    /// a `(params) => ret` value has one calling convention regardless of
    /// whether it captures. `None` for an ordinary named function, whose
    /// signature carries no env slot — a named `fn` used as a value gets a
    /// synthesised env-leading adapter at the `FnValue` site instead.
    ///
    /// Stage 0 only ever stores [`ClosureEnvLayout::default`] (empty) —
    /// the env pointer is passed null and never read.
    /// `#[serde(default)]` keeps the derive total for metadata blobs
    /// predating the field (rejected wholesale by the schema-version
    /// gate, never silently defaulted).
    #[serde(default)]
    pub closure_env: Option<ClosureEnvLayout>,
    /// Statement count after `alwaysinline` callees are folded in — the size the
    /// backend works on. Stamped by `hir_analyses::inline_decision`, read by
    /// codegen to weigh a function when splitting across codegen units.
    ///
    /// A wrong value costs a worse-balanced partition, never a different
    /// program. Never serialised: a generic stdlib body is monomorphised in the
    /// consuming compilation, which runs the pass itself.
    #[serde(skip)]
    pub expanded_size: u32,
    /// Whether the returned value can be the null a zeroed `Shared<T>` slot
    /// holds: `NonNull` when every value the body returns is one its frame
    /// proves. Stamped by `hir_passes::local_nullability`, read through
    /// [`PointerNullability::admits_nonnull_attr`] for the return's `nonnull`.
    /// Not persisted, for the reason a parameter's is not.
    #[serde(skip)]
    pub return_nullability: PointerNullability,
    /// The function a heavy branch of which this body is — set by
    /// `axle_sema::hir_passes::branch_outline` on the function it creates,
    /// `None` on every function written in source. `inline_decision` reads it
    /// to keep the body out of line. Not persisted: a generic template or a
    /// carried body is never split, so no body the blob carries has one.
    #[serde(skip)]
    pub split_from: Option<FunctionId>,
    /// What the source declared of how often the function runs — `Cold` under
    /// `@heat(cold)`. `hir_analyses::cold_fn` reads it into
    /// `HirProgram::cold_functions`, and `inline_decision` keeps a cold body
    /// out of line.
    #[serde(default)]
    pub heat: Heat,
    /// What the source asked of inlining — `@inline(always)` or
    /// `@inline(never)`. `inline_decision` reads it ahead of any size rule.
    #[serde(default)]
    pub inline_request: InlineRequest,
    /// Whether calling the function may park the calling task — see [`Wait`].
    ///
    /// Declared by a native (`@wait(parks)`), since nothing in the compilation
    /// can see what its Rust body waits on; carried across the stdlib metadata
    /// for every function the stdlib build found parking, since a user
    /// compilation receives those bodiless. `axle_hir_facts`' frame-suspension
    /// fact seeds from it, which is what makes an `async fn` that reaches one
    /// E0767.
    #[serde(default)]
    pub wait: Wait,
}

/// Whether calling a function may park the calling task: its frame, or one it
/// calls on the same stack, waits on something another task or the kernel
/// releases — a channel, a lock, a latch, a blocking call handed to a worker.
///
/// `Returns` is the default for the reason that it is only a claim about the
/// body the compilation cannot see: a body it *can* see is read for its own
/// waits, and a native that says nothing is taken at its word.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Wait {
    /// Calling it never parks the caller.
    #[default]
    Returns,
    /// `@wait(parks)`: calling it may park the caller's task — or drive the
    /// thread's loop in place, when the caller is not a task.
    Parks,
}

/// How often a function's source declares it runs, written `@heat(…)` — the
/// words are [`super::AnnotationValue`]'s.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Heat {
    /// Nothing declared: the analyses and LLVM judge.
    #[default]
    Unmarked,
    /// `@heat(cold)`: rarely run. Kept out of line, its call sites laid out as
    /// unlikely — the path that stuffs a byte, reports an error, grows a
    /// buffer.
    Cold,
}

/// What a function's source asks of inlining, written `@inline(…)` — the words
/// are [`super::AnnotationValue`]'s.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum InlineRequest {
    /// Nothing asked: `inline_decision` judges by size.
    #[default]
    Unmarked,
    /// `@inline(always)`: folded into every caller, wherever folding is legal.
    Always,
    /// `@inline(never)`: kept out of line.
    Never,
}

/// Compiler hint to the LLVM inliner — set by sema, read by codegen.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum InlineHint {
    /// No hint — let LLVM's cost model decide.
    #[default]
    None,
    /// `inlinehint` — soft suggestion. Sema picks this when the
    /// body has at most `axle_common::limits::INLINE_HINT_STMT_THRESHOLD`
    /// statements but isn't a single-return-leaf.
    Hint,
    /// `alwaysinline` — body is a single trivial expression, must
    /// inline regardless of opt level (the `is_trivial` rule).
    Always,
    /// `noinline` — the body was moved out of a caller so the caller folds
    /// small (`HirFunction::split_from`); folding it back undoes the move.
    Never,
}

impl HirFunction {
    /// The member this function declares, without its class qualifier — `"write"`
    /// for a `HashMap.write`, the function's own name for a free one.
    ///
    /// A method's HIR name is qualified (`Class.member`, see [`crate::naming`]),
    /// uniformly: a user-declared method, an Axle-bodied stdlib method and the
    /// synthesised native stub of an FFI one all carry it. So a reader that
    /// means the *member* — a runtime hook lookup, a completion filter hiding an
    /// internal `__release` — comes through here instead of testing a spelling
    /// the qualifier makes it miss.
    pub fn member_name(&self) -> &str {
        naming::short_method_name(&self.name)
    }

    /// The symbol the linker resolves this function by: the one its `@link`
    /// names when there is one, else its HIR name.
    pub fn linked_symbol(&self) -> &str {
        self.link_symbol.as_deref().unwrap_or(&self.name)
    }

    /// A placeholder function reserving a `FunctionId` slot before its real
    /// signature and body are known: `Free` kind, empty body, every analysis
    /// field defaulted. `push_function` assigns the real id at push time, so a
    /// pre-filled `id` would mislead — it is left at its `Default`.
    pub fn placeholder(name: String, span: Span) -> Self {
        Self {
            kind: HirFunctionKind::Free,
            name,
            body: HirBlock::empty(span),
            span,
            ..Default::default()
        }
    }

    /// The parameter that carries the implicit receiver, if this function has
    /// one.
    ///
    /// **The single point that answers "which parameter is `self`".** Both
    /// facts it reads are *declared* by the pass that gave the function its
    /// receiver, at the moment it did so — neither is recovered from a
    /// spelling. Comparing `p.name` against `"self"` reads instead a string
    /// chosen for the reader, and a rename of that convention would silently
    /// turn every receiver into an ordinary parameter — which is how a
    /// `nocapture` / `readonly` gets stamped on a receiver written through.
    ///
    /// Two facts rather than one because the two producers stamp different
    /// ones, and neither is complete alone:
    ///
    /// * [`HirFunctionKind::self_param`] — the AST→HIR builder names the
    ///   receiver's [`ParamId`] on the kind of every method, constructor and
    ///   destructor it lowers.
    /// * [`Self::self_abi`] — the shape the receiver crosses the ABI in, which
    ///   the two producers that leave the kind `Free` state instead: a stdlib
    ///   method synthesised from metadata (call-site dispatch reads the `Free`
    ///   kind to decide whether to inject a receiver) and a trait-default or
    ///   primitive `impl Self` body. Anything other than
    ///   [`SelfAbiKind::None`] is a receiver, and it is always `params[0]`.
    ///
    /// A function with neither has no receiver: a free function, or a
    /// `static fn`, whose first parameter is an ordinary argument.
    pub fn receiver_param(&self) -> Option<ParamId> {
        if let Some(id) = self.kind.self_param() {
            return Some(id);
        }
        if self.self_abi == SelfAbiKind::None {
            return None;
        }
        self.params.first().map(|p| p.id)
    }

    /// The ids of the locals whose `stamp` reads `true`.
    ///
    /// The shape every `LocalId`-keyed verdict a pass is handed takes: read off
    /// each binding's own field, so the fact travels with the node rather than
    /// being looked up by id in a table a later re-materialisation would leave
    /// behind.
    pub fn locals_stamped(&self, stamp: impl Fn(&binding::HirLocal) -> bool) -> HashSet<LocalId> {
        self.locals
            .iter()
            .filter(|local| stamp(local))
            .map(|local| local.id)
            .collect()
    }

    /// `true` when the caller reads what the body evaluates to — its tail
    /// expression is the returned value, so a pass may not take it out of
    /// `result` and leave the function without one.
    pub fn body_yields_value(&self) -> bool {
        !matches!(self.return_type, HirType::Unit)
    }

    /// `true` when the stamped [`Self::visibility`] is [`Visibility::Private`] —
    /// see the field for why the privacy convention makes a private method's
    /// call sites enumerable. The `__`→`Private` derivation itself happens once,
    /// at build time ([`Visibility::of_member_name`]).
    pub fn is_private(&self) -> bool {
        matches!(self.visibility, Visibility::Private)
    }

    /// `true` when the body is still the synchronous one the author wrote — what
    /// a whole-program pass that rewrites bodies or stamps facts about them may
    /// touch.
    ///
    /// The three refusals share one failure shape: the pass would read control
    /// flow that is no longer the source's, or re-decide a placement already
    /// decided. A **native** fn has no body at all; an **async** body has been
    /// rewritten into a state machine by `async_lowering`; a **carried** body
    /// was rebuilt from a precompiled generic's template and already holds the
    /// drop / refcount / escape decisions the stdlib build made, so re-deciding
    /// them desyncs them (double free, unbalanced refcount, free of a stack
    /// pointer).
    ///
    /// A pass whose own question *is* about one of the three — the frame
    /// layout, the carried template — reads [`crate::HirProgram::functions`]
    /// directly.
    pub fn is_rewritable_body(&self) -> bool {
        !self.is_native && !self.is_async && !self.carried_body
    }

    /// `true` when this function's `body` is the program's source-level control
    /// flow — what a pass that reads statement order may analyse.
    ///
    /// Three shapes answer `false`: a **native** shim has no body at all; an
    /// **async** body holds the `while(true)` dispatch machine `async_lowering`
    /// built, so its order is the machine's, not the source's; a **template**
    /// body ([`Self::is_template_body`]) is emitted by no one — its
    /// monomorphised instances carry the work, so a fact stamped here reaches
    /// no machine code.
    ///
    /// Neither door implies the other: [`Self::is_rewritable_body`] refuses a
    /// carried body that a reader may still analyse, and admits a template body
    /// this one refuses.
    pub fn is_source_body(&self) -> bool {
        !self.is_native && !self.is_async && !self.is_template_body
    }

    /// Iterator over parameters declared `mut<T>`. Used by the
    /// E0281-emitting walker that flags `mut<T>` params declared
    /// but never assigned in the body.
    pub fn mut_params(&self) -> impl Iterator<Item = &HirParameter> {
        self.params
            .iter()
            .filter(|p| p.ownership == OwnershipKind::Mutable)
    }

    /// Stamp [`Self::escapes`] — the fact's one write door (CONV-040).
    /// `hir_analyses::may_throw` is the single pass that concludes it.
    pub fn set_escapes(&mut self, escapes: crate::ErrorMask) {
        self.escapes = escapes;
    }

    /// Stamp [`Self::may_throw`] — the fact's one write door (CONV-040).
    /// `hir_analyses::may_throw` is the single pass that concludes the flag.
    pub fn set_may_throw(&mut self, may_throw: bool) {
        self.may_throw = may_throw;
    }

    /// Stamp [`Self::accessor`] — the fact's one write door (CONV-040).
    /// `hir_analyses::bounds::relational::interproc::accessor_stamp` is the
    /// single pass that concludes it; `None` records that the body is not one.
    pub fn set_accessor(&mut self, accessor: Option<HirAccessor>) {
        self.accessor = accessor;
    }

    /// Stamp [`Self::returns_fresh_alloc`] — the fact's one write door.
    ///
    /// Three passes conclude it: `hir_passes::drop_insertion` from the return
    /// paths, `hir_passes::async_lowering` when it replaces the declared return
    /// with a resume code, and the stdlib synthesis that re-states an extern's
    /// stamp. Several writers on one fact is the case CONV-040 names a door
    /// for, so `git grep set_returns_fresh_alloc` states who concluded it.
    pub fn set_returns_fresh_alloc(&mut self, returns_fresh_alloc: crate::Stamped<bool>) {
        self.returns_fresh_alloc = returns_fresh_alloc;
    }

    /// Stamp [`Self::atomic_lowering`] — the fact's one write door.
    /// `hir_analyses::atomic_lowering` is the single pass that concludes it.
    pub fn set_atomic_lowering(&mut self, atomic_lowering: Option<AtomicLowering>) {
        self.atomic_lowering = atomic_lowering;
    }

    /// Stamp [`Self::async_frame_drops`] — the fact's one write door.
    /// `hir_passes::async_lowering` concludes it from the locals it hoists into
    /// the frame.
    pub fn set_async_frame_drops(&mut self, async_frame_drops: Vec<AsyncFrameDrop>) {
        self.async_frame_drops = async_frame_drops;
    }

    /// Stamp [`Self::async_array_drops`] — the fact's one write door.
    /// `hir_passes::async_lowering` concludes it from the array releases it finds
    /// in the frame-rewritten body.
    pub fn set_async_array_drops(&mut self, async_array_drops: Vec<AsyncFrameArrayDrop>) {
        self.async_array_drops = async_array_drops;
    }

    /// Stamp [`Self::async_result_drop`] — the fact's one write door.
    /// `hir_passes::async_lowering` concludes it from the logical return type
    /// it replaces with a resume code.
    pub fn set_async_result_drop(&mut self, async_result_drop: Option<AsyncDropKind>) {
        self.async_result_drop = async_result_drop;
    }

    /// Stamp [`Self::wait`] after construction — the one write door once the
    /// function exists. A source function states it in its literal, read off
    /// its own `@wait`; an import synthesised from stdlib metadata states it
    /// here, from the export that carried it.
    pub fn set_wait(&mut self, wait: Wait) {
        self.wait = wait;
    }

    /// Stamp `effective_return_type` from the source return type +
    /// the C-runtime `void main() → i32 main()` promotion rule.
    ///
    /// Sema's pipeline runs this once on every function via
    /// `axle_sema::hir_analyses::main_signature::run`;
    /// the helper is also exposed here on the HIR type so test
    /// fixtures that build `HirFunction` directly can apply the
    /// same rule without depending on sema — "codegen reads,
    /// sema decides": a single source of truth reachable from
    /// every layer that needs the answer.
    ///
    /// An async resume function is the third case: `lower_async`
    /// already mutated it into a coroutine state machine with the
    /// `i64 (ptr)` resume ABI (`async_frame` stamped, every suspension
    /// and valued return widened to `i64`). This analysis runs *after*
    /// that transform, so it must preserve the `I64` it set — promoting
    /// back to the logical `T` would declare the function `T` while its
    /// body returns `i64`, an IR type mismatch that runs by accident at
    /// `-O0` (eax/rax overlap) but fails LLVM ISel under optimisation.
    pub fn promote_main_signature(&mut self) {
        self.effective_return_type = self.promoted_effective_return_type();
    }

    /// The effective LLVM-side return type [`Self::promote_main_signature`]
    /// would stamp, computed from the signature fields alone
    /// (`async_frame` / `name` / `return_type`) with no body access and
    /// no mutation. Lets a cold-path caller (e.g. a test fixture that
    /// bypassed sema's `main_signature::run`) obtain the promoted type
    /// without cloning the whole `HirFunction`. `promote_main_signature`
    /// delegates here so the promotion rule stays single-sourced.
    pub fn promoted_effective_return_type(&self) -> HirType {
        if self.async_frame.is_some() {
            HirType::I64
        } else if self.is_program_entry() && matches!(self.return_type, HirType::Unit) {
            HirType::I32
        } else {
            self.return_type.clone()
        }
    }

    /// `true` for the program's entry point.
    ///
    /// The single place the entry-point naming convention is read. It was
    /// `f.name == fn_name::MAIN` at five sites across sema and codegen —
    /// deciding the return-type promotion, the SIMD / class-registry /
    /// hash-seed prologues, the non-negative-parameter gate and the exit
    /// policy — with no single point of truth anywhere in the pipeline. A
    /// change to the convention had to be found at every comparison rather
    /// than made once, and a site that was missed would simply stop
    /// recognising the entry point, quietly.
    ///
    /// A method rather than a stamped field on purpose: cold paths (a codegen
    /// test fixture that bypassed sema) ask this before any analysis has run,
    /// and a field would answer `false` there — which is exactly how
    /// `promoted_effective_return_type` came to be callable without sema in
    /// the first place.
    pub fn is_program_entry(&self) -> bool {
        self.name == fn_name::MAIN
    }
}

/// A lambda body, stored separately from the `HirExpr::Lambda(LambdaId)`
/// reference that introduces it.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirLambda {
    pub id: LambdaId,
    pub params: Vec<HirParameter>,
    pub return_type: HirType,
    pub body: HirBlock,
    pub is_async: bool,
    pub span: Span,
}

#[cfg(test)]
mod promote_signature_tests {
    use super::*;
    use crate::TypeId;

    #[test]
    fn test_promote_main_signature_async_resume_stays_i64() {
        // The async-lowering transform set the i64 resume ABI; this
        // analysis runs after it and must not promote it back to the
        // logical `T` (the -O>=1 "Cannot emit physreg copy" regression).
        let mut f = HirFunction {
            name: "leaf".to_string(),
            return_type: HirType::I32,
            async_frame: Some(TypeId::new(15)),
            ..Default::default()
        };
        f.promote_main_signature();
        assert_eq!(f.effective_return_type, HirType::I64);
    }

    #[test]
    fn test_promote_main_signature_void_main_becomes_i32() {
        let mut f = HirFunction {
            name: fn_name::MAIN.to_string(),
            return_type: HirType::Unit,
            ..Default::default()
        };
        f.promote_main_signature();
        assert_eq!(f.effective_return_type, HirType::I32);
    }

    #[test]
    fn test_default_self_abi_is_a_free_function_that_strips_nothing() {
        // The conservative shape: a `HirFunction` built without a receiver has
        // none, so the LLVM signature drops no leading parameter. Defaulting to
        // the stripping variant would declare every unstamped function one
        // parameter short of its call sites.
        let f = HirFunction::default();
        assert_eq!(f.self_abi, SelfAbiKind::None);
        assert_eq!(f.self_abi.stripped_leading_params(), 0);
    }

    #[test]
    fn test_self_abi_survives_a_metadata_round_trip() {
        // The receiver shape is an ABI contract, not a re-derivable conclusion:
        // a carried stdlib method body monomorphised in a user compilation must
        // arrive with the same receiver it was declared with.
        let synthesized = SelfAbiKind::SynthesizedNotPassed;
        let f = HirFunction {
            name: "m".to_string(),
            self_abi: synthesized,
            ..Default::default()
        };
        let cfg = bincode::config::standard();
        let bytes = bincode::serde::encode_to_vec(&f, cfg).expect("encode");
        let (back, _): (HirFunction, usize) =
            bincode::serde::decode_from_slice(&bytes, cfg).expect("decode");
        assert_eq!(back.self_abi, synthesized);
        assert_eq!(back.self_abi.stripped_leading_params(), 1);
    }

    #[test]
    fn test_promote_main_signature_plain_fn_keeps_return_type() {
        let mut f = HirFunction {
            name: "compute".to_string(),
            return_type: HirType::F64,
            ..Default::default()
        };
        f.promote_main_signature();
        assert_eq!(f.effective_return_type, HirType::F64);
    }
}
