//! [`PassId`] — which analysis concluded a fact.

use serde::{Deserialize, Serialize};

/// The pass that concluded a fact.
///
/// One variant per *concluding pass*, not per row of the schedule. A variant
/// reaches the HIR only through a `Stamped<…>` field — the field is what
/// carries the id — so a pass whose fact rides a bare field today
/// (`static_buf_count`, `idx_signedness`, a `CtorDisposition`) is named here
/// with no `PassId::<V>` site to reach it yet: the variant is the vocabulary a
/// dump reads, and it joins the wire the moment that field is promoted.
///
/// Kept in the same vocabulary as `axle_sema::hir_analyses::schedule`'s pass
/// names so a dump line and a schedule entry read as the same thing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum PassId {
    /// Not stamped by an analysis — the value lowering produced, or a default
    /// no pass has revisited. The conservative origin.
    #[default]
    Lowering,
    /// `hir_analyses::range` — the per-value interval interpreter.
    Range,
    /// `hir_analyses::relational` — the difference-bound engine and its tiers.
    Relational,
    /// `hir_analyses::len_source` — the length-source completion.
    LenSource,
    /// `hir_analyses::buf_count` — the stale-count repair.
    BufCount,
    /// `hir_analyses::index_signedness` — index non-negativity and signedness.
    IndexSignedness,
    /// `hir_analyses::length_narrowing` — the width a container's own size
    /// accessor commits to.
    LengthNarrowing,
    /// `hir_analyses::bounds_dom` — the dominating-guard walk.
    BoundsDom,
    /// `hir_analyses::bounds_redundancy` — the redundant-guard elimination.
    BoundsRedundancy,
    /// `hir_analyses::loop_bounds_hoist` — the preheader precheck.
    LoopBoundsHoist,
    /// `hir_analyses::loop_shape` — trip count, alignment, independence.
    LoopShape,
    /// `hir_analyses::alloc_routing` — the allocation tier decision.
    AllocRouting,
    /// `hir_analyses::div_guard` — the proven-positive divisor walk.
    DivGuard,
    /// `hir_analyses::loop_invariant_divisor` — the loop-invariant divisor scan.
    LoopInvariantDivisor,
    /// `hir_analyses::assume_utility` — the filter that withholds a proven bound
    /// nothing downstream can act on.
    AssumeUtility,
    /// `hir_analyses::thread_locality` — the per-class `spawn`-confinement proof
    /// behind every non-atomic refcount operation.
    ThreadLocality,
    /// `hir_passes::param_rc_convention` — whether a parameter retains the
    /// reference it is handed.
    ParamRcConvention,
    /// `hir_analyses::param_ref_attrs` — the by-reference parameter attributes
    /// (no write through, no escape, write-only).
    ParamRefAttrs,
    /// `hir_passes::drop_insertion` — scope-exit releases, and the freshness of
    /// an allocation a function returns.
    DropInsertion,
    /// `hir_passes::ctor_inline` — the constructor-body splice at an allocation
    /// site.
    CtorInline,
    /// A codegen-internal contract rather than a proof: an intrinsic whose
    /// signature is unchecked by construction. Named so a dump distinguishes
    /// "proven safe" from "unchecked by contract", which are very different
    /// things to read on an elided check.
    IntrinsicContract,
}
