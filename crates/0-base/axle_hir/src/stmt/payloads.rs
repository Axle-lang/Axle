//! Payload structs + small enums carried by `HirStmtKind` variants.
//! Kept together so adding a new statement shape touches one file
//! for the data and one file (mod.rs) for the discriminant.

use axle_common::Mutability;
use axle_diagnostics::Span;

use super::{HirBlock, HirBoundsPrecheck, HirStmt, LoopUnrollDirective};
use crate::expr::{HirExpr, HirLenSource, HirRangeBinary};
use crate::ids::{FunctionId, LocalId, TypeId};
use crate::ty::HirType;
use crate::verdict::MonitorExclusion;

/// `throw expr;` payload. `thrown_class` is the resolved class id
/// after sema peels pointer/nullable wrappers off `value.ty` — the
/// id codegen passes to `__axle_throw`. `None` for non-class throws
/// (the abort path doesn't need a class id, and the dispatch chain
/// treats it as "doesn't match any catch"). Sema's `stmt::exceptions`
/// is the sole writer.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirThrowStmt {
    pub value: HirExpr,
    pub thrown_class: Option<TypeId>,
    /// `true` when the throwing frame is the thrown object's sole owner, so
    /// nothing else will release it once the throw has handed it on. Stamped
    /// by `drop_insertion`, which reads its ledger: an allocation made here, a
    /// call proven to hand storage over, or a name this frame both holds the
    /// release for and acquired. Holding alone is not ownership — a local bound
    /// to a container's field is filed against that field's backing, and the
    /// container's destructor releases the same object. A borrowed parameter
    /// and a `catch` binding hold no release at all. All three stay `false`:
    /// a leak, never a double free.
    ///
    /// Read only by the lowering that hands no pointer on: a stdlib exception
    /// leaves the frame through `axle_native_throw(name, message)`, so the
    /// instance has no later owner and the throw site is the last place it can
    /// be released. Every other lowering gives the runtime the pointer, and the
    /// `catch` releases it (`HirCatchClause::binding_owned`).
    #[serde(default)]
    pub value_owned: bool,
}

/// Variable declaration payload — `let` / `const`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirVariableDecl {
    pub local: LocalId,
    pub name: String,
    pub ty: HirType,
    pub init: Option<HirExpr>,
    pub mutability: Mutability,
}

/// `if` statement payload with an optional `else` / `else if` arm.
///
/// The single `else_arm` makes "block vs else-if" a sum type: an `if`
/// can carry a terminal `else { … }` **or** an `else if …` chain **or**
/// nothing — never both at once (the illegal state a separate
/// `(else_block, else_if)` pair could represent is now unrepresentable).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirIfStmt {
    pub condition: HirExpr,
    pub then_block: HirBlock,
    pub else_arm: Option<HirElse>,
}

/// The else arm of an `if`: a terminal block or an `else if` chain.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub enum HirElse {
    /// A terminal `else { … }` block.
    Block(HirBlock),
    /// An `else if …` chain, carried as the nested `if` statement.
    ElseIf(Box<HirStmt>),
}

/// Borrowed view of an `if`'s else arm. Mirror of [`HirElse`] holding
/// references, returned by [`HirIfStmt::else_branch`].
pub enum HirElseRef<'a> {
    /// A terminal `else { … }` block.
    Block(&'a HirBlock),
    /// An `else if …` chain, carried as the nested `if` statement.
    ElseIf(&'a HirStmt),
}

/// Which arm of an `if` is provably always-cold — leaves the enclosing
/// function via `throw`, or unconditionally calls a `cold` (always-throw)
/// function, on **every** path through that arm.
///
/// Stamped per-`if` (keyed by the condition node) into
/// [`crate::HirProgram::cold_if_arms`] by
/// `axle_sema::hir_analyses::cold_fn`, and read by codegen's
/// `stmt::if_stmt` lowering, which attaches a `!prof` `branch_weights`
/// node skewing the optimiser's block layout away from the cold arm.
///
/// Advisory only: the weight steers LLVM's layout / inlining heuristics
/// and never changes program semantics, so a wrong or missing value can
/// only pessimise, never miscompile. `Neither` — the default, and the
/// value when **both** arms or **no** arm is cold — attaches no metadata
/// (a branch with two cold arms gains nothing from a weight).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ColdArm {
    /// Neither arm is provably always-cold, or both are — no useful weight.
    #[default]
    Neither,
    /// The `then` block is provably always-cold; the false edge is hot.
    Then,
    /// The `else` arm is provably always-cold; the true edge is hot.
    Else,
}

impl HirIfStmt {
    /// `true` when this `if` carries any `else` / `else if` arm.
    pub fn has_else(&self) -> bool {
        self.else_arm.is_some()
    }

    /// The else arm as a borrowed view, or `None` for a bare `if`.
    pub fn else_branch(&self) -> Option<HirElseRef<'_>> {
        match &self.else_arm {
            Some(HirElse::Block(block)) => Some(HirElseRef::Block(block)),
            Some(HirElse::ElseIf(stmt)) => Some(HirElseRef::ElseIf(stmt)),
            None => None,
        }
    }

    /// The terminal `else { … }` block, if the else arm is a block
    /// (`None` for a bare `if` or an `else if` chain).
    pub fn else_block(&self) -> Option<&HirBlock> {
        // Exhaustive (no `_`): a new `HirElse` variant must be classified
        // here rather than silently returning `None`.
        match &self.else_arm {
            Some(HirElse::Block(block)) => Some(block),
            Some(HirElse::ElseIf(_)) | None => None,
        }
    }

    /// The `else if …` chain, if the else arm is one (`None` for a bare
    /// `if` or a terminal `else` block).
    pub fn else_if(&self) -> Option<&HirStmt> {
        match &self.else_arm {
            Some(HirElse::ElseIf(stmt)) => Some(stmt),
            Some(HirElse::Block(_)) | None => None,
        }
    }
}

/// Optimisation metadata shared by the four loop payloads
/// (`While` / `DoWhile` / `ForLoop` / `ForOf`).
#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct HirLoopMeta {
    /// `@vectorize` hint copied verbatim from the AST. Codegen
    /// attaches an `!llvm.loop` metadata node carrying the matching
    /// `llvm.loop.vectorize.enable` property when this is `Some`.
    pub vectorize_hint: Option<axle_common::VectorizeHint>,
    /// `true` when every arena allocation in the body is provably
    /// confined to one iteration. Codegen wraps the body between
    /// `axle_arena_mark` and `axle_arena_reset_to_mark`.
    pub arena_per_iteration: bool,

    /// `true` when that per-iteration scope also registers an arena finalizer
    /// ([`crate::HirArenaAllocation::finalizer`]) — the loop's twin of
    /// [`HirFunction::uses_arena_finalizers`], kept separate from
    /// [`Self::arena_per_iteration`] on the same argument.
    ///
    /// A per-iteration rewind recycles the body's chunks every time round, so a
    /// registration made inside it names storage the *next* iteration hands
    /// out again. The scope therefore owes the same watermark pair a function
    /// scope owes — capture at the mark, run before the rewind — and this flag
    /// is what makes it emit them.
    ///
    /// Implies `arena_per_iteration` — a body that is not
    /// per-iteration scoped rewinds with its function, which runs its own.
    ///
    /// Defaults to `false`, which emits neither call. Wrong that way a
    /// registered teardown runs late (at the function's rewind) over storage
    /// the loop already recycled — which is why the flag is written by the same
    /// pass, over the same body, as the one it implies.
    pub arena_finalizers_per_iteration: bool,
    /// Final unroll / vectorise directive, decided by sema's
    /// `loop_unroll` analysis.
    pub unroll_directive: LoopUnrollDirective,
    /// Proven upper bound on this loop's iteration count, decided by
    /// sema's `trip_count` analysis. Codegen's back-edge `!prof` weight
    /// is a function of it: `Unknown` keeps the untightened default,
    /// a proven bound weights the back-edge by the bound itself.
    ///
    /// Defaults to [`crate::HirTripCount::Unknown`], which is exactly the
    /// weighting every loop carried before the analysis existed — so an
    /// un-run pass costs the refinement and nothing else.
    ///
    /// `#[serde(default)]` matches the sibling stamps' spelling; the
    /// mechanism that actually rejects a stale `stdlib_meta.bin` is the
    /// `CURRENT_SCHEMA_VERSION` bump, because bincode is positional and
    /// never learns a field was absent.
    #[serde(default)]
    pub trip_count: crate::HirTripCount,
}

impl HirLoopMeta {
    /// Meta as lowered from source: the `@vectorize` hint carried
    /// verbatim, the analysis-stamped fields at their pre-analysis
    /// defaults (`loop_arena_scope` / `loop_unroll` / `trip_count` fill
    /// them later).
    pub fn from_source_hint(vectorize_hint: Option<axle_common::VectorizeHint>) -> Self {
        Self {
            vectorize_hint,
            ..Self::default()
        }
    }

    /// Tell the vectoriser to leave this loop scalar, unless a rule already
    /// decided its directive.
    ///
    /// The refinement door for a pass that learns a loop is too short *after*
    /// `loop_unroll` ran: only [`LoopUnrollDirective::Inherit`] is replaced, so
    /// a source annotation, an unroll boost or an earlier `NoVectorize` stands
    /// and the refinement can never loosen what another rule chose. Returns
    /// whether the directive changed.
    pub fn refine_inherited_to_no_vectorize(&mut self) -> bool {
        if self.unroll_directive != LoopUnrollDirective::Inherit {
            return false;
        }
        self.unroll_directive = LoopUnrollDirective::NoVectorize;
        true
    }
}

/// `while cond { body }` payload.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirWhileStmt {
    pub condition: HirExpr,
    pub body: HirBlock,
    /// Access groups prechecked once before the loop, whose guards the body
    /// then runs `Elided` — stamped by
    /// [`axle_sema::hir_analyses::loop_bounds_hoist`] on the outermost loop of
    /// the nest a group spans. Empty otherwise.
    #[serde(default)]
    pub bounds_prechecks: Vec<HirBoundsPrecheck>,
    pub meta: HirLoopMeta,
}

/// `do { body } while cond` payload.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirDoWhileStmt {
    pub body: HirBlock,
    pub condition: HirExpr,
    pub meta: HirLoopMeta,
}

/// C-style `for (init; cond; update) { body }` payload.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirForLoopStmt {
    pub init: Option<Box<HirStmt>>,
    pub condition: Option<HirExpr>,
    pub update: Option<HirExpr>,
    pub body: HirBlock,
    /// Access groups prechecked once, after `init` and before the first test
    /// — the guard an access the body makes unchecked stands on. Written by
    /// `hir_passes::auto_vectorize` for the vector main loop, whose lane loads
    /// and stores carry no per-access guard, and appended to by
    /// `loop_bounds_hoist`. Empty otherwise.
    #[serde(default)]
    pub bounds_prechecks: Vec<HirBoundsPrecheck>,
    pub meta: HirLoopMeta,
}

/// `for x of iterable { body }` payload.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirForOfStmt {
    pub pattern: HirForPattern,
    pub iterable: HirExpr,
    pub body: HirBlock,
    /// Access groups prechecked once before the loop, whose guards the body
    /// then runs `Elided`. Empty unless
    /// [`axle_sema::hir_analyses::loop_bounds_hoist`] proved them; meaningful
    /// only after the analysis ran.
    #[serde(default)]
    pub bounds_prechecks: Vec<HirBoundsPrecheck>,
    /// `true` when `body` reaches an outer-`continue` (i.e. one
    /// targeting THIS loop, not a nested inner loop). Codegen reads
    /// the flag to pick between two emission shapes:
    ///
    /// - `true` → dedicated `update_bb` so the `continue` has a
    ///   stable branch target before the increment.
    /// - `false` → fold the increment into the body's tail, saving
    ///   a basic block + a latch branch.
    ///
    /// Computed by [`axle_sema::hir_analyses::loop_shape::run`].
    /// Defaults to `false`; the field stays meaningful only after
    /// the analysis ran. `#[serde(default)]` keeps pre-field
    /// `stdlib_meta.bin` blobs deserialisable, matching the sibling
    /// `bounds_prechecks`.
    #[serde(default)]
    pub has_outer_continue: bool,
    pub meta: HirLoopMeta,
}

/// `try { try_block } catch e : T { body } … finally { body }` payload.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirTryCatchStmt {
    pub try_block: HirBlock,
    pub catches: Vec<HirCatchClause>,
    /// Optional `finally` block — codegen emits it on every exit path
    /// (normal completion, each catch handler, and the rethrow/unwind
    /// path when no catch matches).
    pub finally_block: Option<HirBlock>,
    /// Whether the dispatch chain can fall through every clause — written
    /// through [`Self::set_rethrow`] by `hir_analyses::call_effects` alone.
    /// Not persisted: it is derived from the classes the program numbered.
    #[serde(skip)]
    pub rethrow: crate::Rethrow,
}

impl HirTryCatchStmt {
    /// Stamp [`Self::rethrow`] — the fact's one write door (CONV-040).
    pub fn set_rethrow(&mut self, rethrow: crate::Rethrow) {
        self.rethrow = rethrow;
    }
}

/// `synchronized (lock) { body }` payload — the parenthesised lock is
/// required, so the field is never absent.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirSynchronizedStmt {
    pub lock: HirExpr,
    pub body: HirBlock,
    /// Whether the exclusion this block asks for can be observed by anything —
    /// written through [`Self::set_exclusion`] by
    /// `hir_analyses::memory::monitor_exclusion` alone.
    ///
    /// The monitor is keyed on the address `lock` evaluates to, so it buys
    /// nothing when that address cannot leave the frame that made it. The
    /// analysis proves the operand is one; codegen then emits neither the lock
    /// nor its cleanup. Defaults to [`MonitorExclusion::Observable`], so a site
    /// no analysis reached takes the monitor.
    pub exclusion: MonitorExclusion,
}

impl HirSynchronizedStmt {
    /// Stamp [`Self::exclusion`] — the fact's one write door (CONV-040).
    pub fn set_exclusion(&mut self, exclusion: MonitorExclusion) {
        self.exclusion = exclusion;
    }
}

/// `super(args);` payload — inside a derived-class constructor.
///
/// Sema resolves the base constructor once at lowering time so codegen
/// reads it directly instead of re-walking the `constructors` index on
/// every site. `base_ctor` stays `Option` so a diagnostic-only path
/// (e.g. `super(...)` outside a derived class — already E0001'd) can
/// produce well-formed HIR with a `None` placeholder.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirSuperCall {
    pub args: Vec<HirExpr>,
    /// Resolved base-class constructor. `None` when the surrounding
    /// context has no base or the base has no `__ctor` registered;
    /// codegen falls back to the `constructors` index on that path.
    pub base_ctor: Option<FunctionId>,
}

/// `for i of lo..hi { dst[i] = fill; }` payload — a memset idiom. The
/// pass that synthesises this stmt (`axle_sema::hir_passes::array_idioms`)
/// guarantees:
///   * `dst.ty` is pointer-like and `elem_ty == dst.ty.peel_indexable()`.
///   * the memset byte is settled in `fill_byte` — either a
///     byte-replicable constant ([`FillByte::Const`]) or a loop-invariant
///     runtime value over a single-byte element ([`FillByte::Runtime`]).
///   * `range.lo` / `range.hi` do not reference any local that was
///     introduced inside the original loop body — the bounds are
///     hoistable to the loop preheader.
///
/// `value` keeps the original assignment RHS so the HIR walkers descend
/// into it (analyses, ownership); codegen reads the settled byte off
/// `fill_byte`, never re-deriving it from `value` (CONV-001).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirArrayFillStmt {
    pub dst: HirExpr,
    pub elem_ty: HirType,
    pub range: HirRangeBinary,
    pub value: HirExpr,
    /// The memset byte source, settled by the synthesiser. Codegen
    /// reads this field directly instead of re-running
    /// `axle_hir::array_fill::extract_fill_byte` at lowering time.
    pub fill_byte: FillByte,
}

/// Source of the byte `@llvm.memset` writes for a [`HirArrayFillStmt`].
///
/// The synthesiser proves the fill is memset-able before choosing a
/// variant; codegen only reads it (CONV-001):
///   * [`Self::Const`] — the element's storage bytes are a proven tiling
///     of one constant byte (`extract_fill_byte`), passed straight to the
///     memset as a constant `i8` operand.
///   * [`Self::Runtime`] — a single-byte element (`storage_byte_size ==
///     1`) filled with a loop-invariant, side-effect-free value; codegen
///     evaluates the carried expression once and feeds it as the runtime
///     `i8` memset operand. A multi-byte element cannot be memset from one
///     runtime byte, so it never reaches this variant.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub enum FillByte {
    /// A statically-known replicated byte.
    Const(u8),
    /// A loop-invariant runtime byte for a single-byte element, carrying
    /// the expression codegen lowers once to the memset operand.
    Runtime(HirExpr),
}

/// `for i of lo..hi { dst[i] = src[i]; }` payload — a memcpy idiom.
/// Sema's synthesiser guarantees `dst.ty` and `src.ty` are both
/// indexable buffers, `elem_ty == dst.ty.peel_indexable()`, and that
/// `dst` / `src` denote distinct buffers wherever statically
/// observable; codegen still rejects same-SSA-pointer cases at
/// emission time as a defensive guard. Whether the range lies inside both
/// buffers is [`Self::bounds`]: proven, or checked before the copy.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirArrayCopyStmt {
    pub dst: HirExpr,
    pub src: HirExpr,
    pub elem_ty: HirType,
    pub range: HirRangeBinary,
    /// Lowering shape sema picked for the copy. `Inline { bytes }`
    /// when sema proved a static byte count below
    /// `axle_common::limits::MEMCPY_INLINE_MAX_BYTES` so codegen
    /// routes through `@llvm.memcpy.inline` ; `RuntimeIntrinsic`
    /// otherwise (dynamic count, large count, or non-primitive
    /// element whose storage size sema can't fold).
    pub lower_mode: ArrayBulkMode,
    /// Whether the copied range is proven inside both buffers or must be
    /// checked against their lengths before the copy.
    pub bounds: BulkBounds,
}

/// What stands for the per-element guards a bulk copy replaced.
///
/// The loop it replaces checked each index and stopped the program at the
/// first one past either buffer. A copy checked once before it stops the
/// program on the same input — before copying anything rather than after the
/// in-range prefix, a difference no program can observe once it has stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum BulkBounds {
    /// The range is proven inside both buffers; nothing is checked.
    Proven,
    /// The range is checked against both lengths, read where these sources
    /// say — the ones the guards it replaces read.
    Checked {
        /// Where the destination's element count lives.
        dst_len: HirLenSource,
        /// Where the source's element count lives.
        src_len: HirLenSource,
    },
}

/// Lowering shape for a bulk memory operation (`ArrayCopy`).
///
/// `Inline { bytes }` routes through `@llvm.memcpy.inline` (LLVM
/// guarantees expansion to a fixed load+store sequence) ;
/// `RuntimeIntrinsic` falls back to `@llvm.memcpy` where LLVM's
/// own heuristics pick the form.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ArrayBulkMode {
    /// Static byte count `bytes ∈ 1..=MEMCPY_INLINE_MAX_BYTES`.
    Inline { bytes: u32 },
    /// Dynamic count, zero count, or count above the inline cap.
    RuntimeIntrinsic,
}

/// `for i of lo..hi { a[i + dst_offset] = a[i + src_offset]; }` — a
/// same-array affine index shift recognised by sema's
/// `hir_passes::array_idioms` pass and codegen-lowered to a single
/// `@llvm.memmove` call.
///
/// `dst` and `src` are guaranteed by the synthesiser to denote the
/// **identical** buffer (a bare local, `Cast` peeled, shared by both
/// receivers) — there is no `ArrayBulkMode` lowering choice the way
/// `ArrayCopy` has, because LLVM has no `@llvm.memmove.inline`
/// intrinsic; every move routes through the runtime `@llvm.memmove`.
///
/// The synthesiser only settles this variant for `dst_offset <
/// src_offset` — the one direction under which the loop's original
/// sequential iteration (ascending, unit step) is provably equivalent
/// to `memmove`'s "read everything, then write everything" contract.
/// The opposite direction is a self-cascading write (each iteration
/// can re-read a cell an earlier iteration already overwrote) with no
/// bulk-op equivalent, so it is never rewritten.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirArrayMoveStmt {
    pub dst: HirExpr,
    pub src: HirExpr,
    pub elem_ty: HirType,
    pub range: HirRangeBinary,
    /// Compile-time offset added to the induction value for the
    /// destination index (`dst[i + dst_offset]`).
    pub dst_offset: i64,
    /// Compile-time offset added to the induction value for the
    /// source index (`src[i + src_offset]`). Always `> dst_offset`.
    pub src_offset: i64,
}

/// Pattern binding the iteration variable in a `for-of` / `for-in`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub enum HirForPattern {
    /// Single binding: `for x of items`.
    Identifier(LocalId),
    /// Destructure: `for [a, b] of pairs` — bindings in order.
    Destructure(Vec<LocalId>),
}

/// One `catch variable : T { body }` clause (or `catch v : X | Y` —
/// `exception_types` then holds each union member). The bound
/// variable's type is the single type when there's one, else the
/// common `Exception` base.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirCatchClause {
    pub exception_types: Vec<HirType>,
    pub variable: LocalId,
    pub variable_name: String,
    pub body: HirBlock,
    pub span: Span,
    /// Frame-field index the catch binding was promoted to when its
    /// enclosing function is an `async fn`, `None` otherwise. Stamped
    /// by `async_lowering::rewrite` (which also redirects every read of
    /// the binding to that same frame field); codegen reads it to store
    /// the caught exception pointer into the frame slot the rewritten
    /// reads GEP from, instead of a per-invocation entry alloca that a
    /// resume across a suspension would not preserve.
    #[serde(default)]
    pub frame_field: Option<u32>,
    /// `true` when sema proved the caught exception pointer does **not**
    /// escape the handler — the binding is only read to reach its fields
    /// (`e.message`) and is never aliased into storage that outlives the
    /// catch, so the handler is the caught object's single owner and
    /// codegen frees it at the handler's normal-completion edge
    /// (`hir_codegen::exceptions::dispatch`). `false` (the conservative
    /// default) leaves the object unfreed — a leak, but never a dangling
    /// alias — when the binding may escape or the fact was not analysed.
    /// Stamped by `hir_builder`'s try/catch lowering.
    #[serde(default)]
    pub binding_owned: bool,
}

/// Reference to a declaration that appears nested inside a block.
/// The actual declaration is stored on `HirProgram`; this carrier
/// keeps the statement list homogeneous.
///
/// The specific kind (function / struct / class / …) is resolved
/// via the respective id — only one of the optional ids is set.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum NestedItemRef {
    Function(FunctionId),
    Type(TypeId),
}
