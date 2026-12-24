//! Loop statement payloads and the metadata sema stamps on every loop.

use axle_common::VectorizeHint;
use axle_hir_core::ids::LocalId;
use axle_hir_core::verdict::LoopUnrollDirective;

use crate::expr::HirExpr;
use crate::stmt::{HirBlock, HirBoundsPrecheck, HirStmt, HirStmtKind};

/// Optimisation metadata shared by the four loop payloads
/// (`While` / `DoWhile` / `ForLoop` / `ForOf`).
#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct HirLoopMeta {
    /// `@vectorize` hint copied verbatim from the AST. Codegen
    /// attaches an `!llvm.loop` metadata node carrying the matching
    /// `llvm.loop.vectorize.enable` property when this is `Some`.
    pub vectorize_hint: Option<VectorizeHint>,
    /// `true` when every arena allocation in the body is provably
    /// confined to one iteration. Codegen wraps the body between
    /// `axle_arena_mark` and `axle_arena_reset_to_mark`.
    pub arena_per_iteration: bool,

    /// `true` when that per-iteration scope also registers an arena finalizer
    /// ([`crate::expr::HirArenaAllocation::finalizer`]) — the loop's twin of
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
    /// Defaults to [`axle_hir_core::verdict::HirTripCount::Unknown`], which is exactly the
    /// weighting every loop carried before the analysis existed — so an
    /// un-run pass costs the refinement and nothing else.
    ///
    /// `#[serde(default)]` matches the sibling stamps' spelling; the
    /// mechanism that actually rejects a stale `stdlib_meta.bin` is the
    /// `CURRENT_SCHEMA_VERSION` bump, because bincode is positional and
    /// never learns a field was absent.
    #[serde(default)]
    pub trip_count: axle_hir_core::verdict::HirTripCount,
    /// Whether the last step of an inclusive range loop stays inside the
    /// counter type, decided by sema's `trip_count` analysis. Codegen's latch
    /// is unconditional when it does and wrap-guarded otherwise; the default
    /// is the guarded one, correct for every bound.
    #[serde(default)]
    pub inclusive_step: crate::stmt::InclusiveStep,
    /// What the loop is for, when the pass that wrote it says so: stamped by
    /// `auto_vectorize` on the loops it emits over whole vectors, read by
    /// `loop_unroll`, which gives them the interleave boost. Defaults to
    /// [`LoopRole::Ordinary`], which earns no boost.
    #[serde(default)]
    pub role: LoopRole,
}

/// What a loop is for, as the pass that wrote it knows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum LoopRole {
    /// A loop the program wrote, or one a rewrite kept as it was.
    #[default]
    Ordinary,
    /// A loop `auto_vectorize` emitted over whole vectors: its interleaved
    /// main loop, or the single-vector loop after it. One dependent vector
    /// operation per iteration, so several iterations in flight are its speed.
    VectorMain,
}

impl HirLoopMeta {
    /// Whether the author wrote `@vectorize(disable)` on the loop.
    pub fn forbids_vectorization(&self) -> bool {
        self.vectorize_hint == Some(axle_common::VectorizeHint::Disable)
    }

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
    /// [`axle_sema_passes::hir_analyses::loop_bounds_hoist`] on the outermost loop of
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

impl HirForLoopStmt {
    /// The local the header declares: it outlives every turn, and no statement
    /// ahead of the loop can name it.
    #[allow(
        clippy::wildcard_enum_match_arm,
        reason = "only a declaration binds a name in a header"
    )]
    pub fn header_local(&self) -> Option<LocalId> {
        match &self.init.as_deref()?.kind {
            HirStmtKind::VariableDecl(decl) => Some(decl.local),
            _ => None,
        }
    }
}

/// `for x of iterable { body }` payload.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirForOfStmt {
    pub pattern: HirForPattern,
    pub iterable: HirExpr,
    pub body: HirBlock,
    /// Access groups prechecked once before the loop, whose guards the body
    /// then runs `Elided`. Empty unless
    /// [`axle_sema_passes::hir_analyses::loop_bounds_hoist`] proved them; meaningful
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
    /// Computed by [`axle_sema_passes::hir_analyses::loop_shape::run`].
    /// Defaults to `false`; the field stays meaningful only after
    /// the analysis ran. `#[serde(default)]` keeps pre-field
    /// `stdlib_meta.bin` blobs deserialisable, matching the sibling
    /// `bounds_prechecks`.
    #[serde(default)]
    pub has_outer_continue: bool,
    pub meta: HirLoopMeta,
}

/// Pattern binding the iteration variable in a `for-of` / `for-in`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub enum HirForPattern {
    /// Single binding: `for x of items`.
    Identifier(LocalId),
    /// Destructure: `for [a, b] of pairs` — bindings in order.
    Destructure(Vec<LocalId>),
}
