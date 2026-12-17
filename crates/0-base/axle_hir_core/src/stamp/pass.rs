//! [`PassId`] — which analysis concluded a fact.

use serde::{Deserialize, Serialize};

/// The pass that concluded a fact.
///
/// One variant per *concluding pass*, not per row of the schedule. A variant
/// reaches the HIR only through a `Stamped<…>` field, which carries the id, so
/// a pass whose fact rides a bare field (`static_buf_count`, `idx_signedness`,
/// a `CtorDisposition`) is named here with no `PassId::<V>` site: the variant
/// is the vocabulary a dump reads, and it joins the wire when that field is
/// wrapped in `Stamped`.
///
/// Kept in the same vocabulary as `axle_sema_passes::hir_analyses::schedule`'s pass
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
    /// Reserved: no pass stamps it. It holds the serialised discriminants of
    /// the variants after it in place, which a removal would shift.
    BufCount,
    /// `hir_analyses::index_signedness` — index non-negativity and signedness.
    IndexSignedness,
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
    /// `hir_analyses::relational::elide_conditional_faults`, the `fault_lower`
    /// row — the bounded accessor call replaced by the
    /// raw store its relational proof covers.
    ///
    /// Appended rather than placed beside `Relational`: `PassId` reaches the
    /// stdlib metadata blob, which bincode writes by variant index.
    FaultLower,
    /// `hir_analyses::range` asking `arith_fit` whether an integer operation's
    /// exact result stays inside its type's window, and the passes that build
    /// arithmetic in range by construction.
    ///
    /// Appended: `PassId` reaches the stdlib metadata blob by variant index.
    ArithFit,
    /// `hir_passes::auto_vectorize` — a scalar remainder access the vector
    /// loop's restated guard already covers. Appended for the same reason as
    /// `FaultLower`.
    AutoVectorize,
}
