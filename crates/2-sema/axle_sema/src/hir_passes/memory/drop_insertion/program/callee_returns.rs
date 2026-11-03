//! What a call hands the caller, over the verdicts proven so far.
//!
//! A `Function` or `Method` target names one body, and its verdict is that
//! body's own (`returns_fresh`). A `TraitMethod` target names none: the
//! receiver's run-time `__type_id` picks the body, so the call's verdict is the
//! **weakest among every body dispatch may reach** — the caller is the result's
//! sole owner only if each implementer hands it over.
//!
//! Entry: the program (for the dispatch rows) and the verdict vector as proven
//! so far. Exit: one answer per call target, which the return-path analysis, the
//! element reclaim proofs and the ledger's acquisition all read. They read it
//! here rather than each resolving a callee, so a target cannot be proven fresh
//! by one reader and aliasing by another.
//!
//! Which way it errs: a target that names no body, a trait with no row, or a row
//! missing its slot answers `Unproven`. That withholds a release — a leak —
//! where guessing would release storage somebody else still owns.

use std::collections::HashMap;

use axle_hir::{FunctionId, HirCallTarget, HirProgram, TypeId};

use axle_hir_facts::ownership::retention::OwnershipFacts;

use crate::hir_analyses::trait_dispatch_rows::build_by_trait;
use crate::hir_passes::memory::drop_insertion::program::returns_fresh::ReturnedStorage;

/// The bodies a call through a trait-typed receiver may run, gathered by trait:
/// one row per implementing class, in contract order.
///
/// Deriving the rows is pure — [`build_by_trait`] walks the class and trait
/// tables, and the coercion boxes lowered for primitive implementers are
/// appended from [`HirProgram::trait_box_rows`], since their class rows only
/// reach `HirProgram::trait_dispatch_rows` in a later analysis. Two instances
/// over one program therefore agree, which is what lets a pass that runs before
/// that analysis build its own and read the same answer.
///
/// The rows name the **declared** classes, which is what makes the join sound
/// here: a monomorphised instance is created after this pass and runs a clone of
/// the declaration's body, so the verdict the clone would earn is the one its
/// declaration already earned.
#[derive(Debug, Default)]
pub(in crate::hir_passes) struct TraitDispatch {
    rows: HashMap<TypeId, Vec<Vec<FunctionId>>>,
}

impl TraitDispatch {
    /// The dispatch rows of `program`, gathered by trait.
    pub(in crate::hir_passes) fn of(program: &HirProgram) -> Self {
        let mut rows = build_by_trait(program);
        for boxed in &program.trait_box_rows {
            rows.entry(boxed.trait_id)
                .or_default()
                .push(boxed.shims.clone());
        }
        Self { rows }
    }

    /// What a call through `target` hands back: the weakest verdict among the
    /// bodies dispatch may reach.
    ///
    /// A target that does not name a trait method, a trait no class implements,
    /// and a row that lacks the body at `method_index` all answer `Unproven`: a
    /// call whose implementer set is not fully known must not read as a vacuous
    /// proof.
    pub(in crate::hir_passes) fn storage(
        &self,
        target: &HirCallTarget,
        proven: &[ReturnedStorage],
    ) -> ReturnedStorage {
        let HirCallTarget::TraitMethod {
            trait_id,
            method_index,
        } = target
        else {
            return ReturnedStorage::Unproven;
        };
        let Some(rows) = self.rows.get(trait_id).filter(|rows| !rows.is_empty()) else {
            return ReturnedStorage::Unproven;
        };
        let index = *method_index as usize;
        let mut weakest = ReturnedStorage::FreshAlloc;
        for row in rows {
            let Some(body) = row.get(index) else {
                return ReturnedStorage::Unproven;
            };
            let Some(handed) = proven.get(body.0 as usize) else {
                return ReturnedStorage::Unproven;
            };
            weakest = weakest.meet(*handed);
        }
        weakest
    }
}

/// The verdict of one call target, read over the callee facts and the verdicts
/// proven so far.
#[derive(Clone, Copy)]
pub(in crate::hir_passes) struct CalleeReturns<'a> {
    /// Resolution and the per-parameter argument conventions.
    pub(in crate::hir_passes) facts: &'a OwnershipFacts,
    pub(in crate::hir_passes) proven: &'a [ReturnedStorage],
    pub(in crate::hir_passes) dispatch: &'a TraitDispatch,
}

impl CalleeReturns<'_> {
    /// The verdict of `target` — see [`ReturnedStorage`].
    pub(in crate::hir_passes) fn verdict(&self, target: &HirCallTarget) -> ReturnedStorage {
        match self.facts.resolve(target) {
            Some(fid) => self
                .proven
                .get(fid as usize)
                .copied()
                .unwrap_or(ReturnedStorage::Unproven),
            None => self.dispatch.storage(target, self.proven),
        }
    }

    /// `true` when the caller is the call's only owner and owes its release.
    pub(in crate::hir_passes) fn hands_over(&self, target: &HirCallTarget) -> bool {
        self.verdict(target).caller_solely_owns()
    }

    /// `true` when the callee keeps argument `i` past the call
    /// ([`OwnershipFacts::retains_arg`]).
    pub(in crate::hir_passes) fn retains_arg(&self, target: &HirCallTarget, i: usize) -> bool {
        self.facts.retains_arg(target, i)
    }
}
