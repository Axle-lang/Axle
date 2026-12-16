//! What `cold_fn` concludes about one function and about one `if`.
//!
//! Entry: a user function, or an `if` with the cold set and the function's
//! fault guard. Exit: a [`Coldness`] or an [`ArmVerdict`] that the stamp and the
//! journal both read, so the line filed is the hint recorded. The classifier
//! itself (`block_cold_exit`, `classify_if`) stays in the parent module.

use std::collections::HashSet;

use axle_hir_core::verdict::{ColdArm, Heat};

use axle_hir::program::HirFunction;

use super::{block_cold_exit, Exit};

/// How a function leaves, as far as the `cold` attribute is concerned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Coldness {
    /// The source declares `@heat(cold)`.
    Declared,
    /// Every path of the body leaves by `throw`.
    EveryPathThrows,
    /// The body is warm: it leaves normally on some path.
    Leaves(NormalExit),
}

/// The way a warm body leaves without throwing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum NormalExit {
    /// Every path exits, and at least one by `return`, `break` or `continue`.
    Returns,
    /// Control can reach the end of the body.
    FallsThrough,
}

impl Coldness {
    /// The coldness of `f`, read from its declared heat and its syntactic exits.
    pub(super) fn of(f: &HirFunction) -> Self {
        if f.heat == Heat::Cold {
            return Coldness::Declared;
        }
        // An empty cold set keeps this the syntactic `throw` rule: a transitive
        // cold call is read by the per-`if` hint, after this set is finished.
        match block_cold_exit(&f.body, &HashSet::new()) {
            Some(Exit::Throw) => Coldness::EveryPathThrows,
            Some(Exit::Other) => Coldness::Leaves(NormalExit::Returns),
            None => Coldness::Leaves(NormalExit::FallsThrough),
        }
    }

    /// Whether the function gets the `cold` attribute.
    pub(super) fn is_cold(self) -> bool {
        match self {
            Coldness::Declared | Coldness::EveryPathThrows => true,
            Coldness::Leaves(_) => false,
        }
    }
}

/// Why an arm is weighted cold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ColdWhy {
    /// The `if` is the function's leading fault guard.
    FaultGuard,
    /// The arm leaves by `throw`, or by a call to a function that always throws.
    LeavesByThrow,
}

/// The conclusion about one `if`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ArmVerdict {
    /// No arm leaves coldly: nothing here was ever a candidate.
    NotACandidate,
    /// Both arms leave coldly, so a weight favours neither side.
    BothCold,
    /// One arm is the unlikely side.
    Cold { arm: ColdArm, why: ColdWhy },
}

impl ArmVerdict {
    /// The hint recorded for codegen's branch weight.
    pub(super) fn cold_arm(self) -> ColdArm {
        match self {
            ArmVerdict::Cold { arm, .. } => arm,
            ArmVerdict::NotACandidate | ArmVerdict::BothCold => ColdArm::Neither,
        }
    }
}
