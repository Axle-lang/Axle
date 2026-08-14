//! [`PassId`] — which analysis concluded a fact, and whether its reasoning
//! survives a renumbering of the nodes.

use serde::{Deserialize, Serialize};

/// The pass that stamped a fact.
///
/// One variant per *writer*, not per pass in the schedule: a pass that stamps
/// nothing has no place here. Kept in the same vocabulary as
/// `axle_sema::hir_analyses::schedule`'s pass names so a dump line and a
/// schedule entry read as the same thing.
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

impl PassId {
    /// Whether this pass's conclusions still hold after the node numbering
    /// changes.
    ///
    /// A pass whose reasoning is *about a node's identity* — it keyed a summary
    /// by node, or it concluded something about one particular call site — has
    /// nothing left to stand on once a subtree is cloned and renumbered: the
    /// clone's nodes were never examined, and the ids it did examine may now
    /// name other nodes. A pass whose reasoning is about a *value* or a *type*
    /// is untouched, because the cloned subtree computes the same value.
    ///
    /// Consumed by [`super::Invalidates::NodeNumbering`]. Total by
    /// construction: a new pass has to answer the question.
    pub fn survives_renumbering(self) -> bool {
        match self {
            // Reason about the identity of a site: an interprocedural summary
            // attached to one call, a guard attached to one access, a splice
            // recorded against one allocation.
            PassId::Relational
            | PassId::BoundsDom
            | PassId::BoundsRedundancy
            | PassId::LoopBoundsHoist
            | PassId::AssumeUtility
            | PassId::LoopInvariantDivisor
            | PassId::CtorInline
            | PassId::DropInsertion => false,
            // Reason about a value, a type or a whole class, all of which a
            // clone reproduces exactly.
            PassId::Lowering
            | PassId::Range
            | PassId::LenSource
            | PassId::BufCount
            | PassId::IndexSignedness
            | PassId::LengthNarrowing
            | PassId::LoopShape
            | PassId::AllocRouting
            | PassId::DivGuard
            | PassId::ThreadLocality
            | PassId::ParamRcConvention
            | PassId::ParamRefAttrs
            | PassId::IntrinsicContract => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_lowering_survives_renumbering() {
        // Lowering's values are transcriptions of the source, which a clone
        // reproduces; resetting them on every clone would erase the source.
        assert!(PassId::Lowering.survives_renumbering());
    }

    #[test]
    fn test_site_keyed_passes_do_not_survive_renumbering() {
        // The failure this names: a spliced constructor recorded against an id
        // the clone does not have, so the clone invokes the constructor a second
        // time.
        assert!(!PassId::CtorInline.survives_renumbering());
        assert!(!PassId::Relational.survives_renumbering());
        assert!(!PassId::DropInsertion.survives_renumbering());
    }

    #[test]
    fn test_type_derived_passes_survive_renumbering() {
        assert!(PassId::ThreadLocality.survives_renumbering());
        assert!(PassId::LenSource.survives_renumbering());
    }
}
