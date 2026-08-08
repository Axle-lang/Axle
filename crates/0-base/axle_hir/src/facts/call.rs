//! What a call site knows about its callee's conditional fault.
//!
//! Carried by [`crate::HirCallExpr`]; written by `axle_sema`'s relational
//! engine, read by codegen's call lowering.

use serde::{Deserialize, Serialize};

/// Whether the fault a callee can raise is live at this particular call.
///
/// Some functions fault only when a predicate holds — a container accessor that
/// throws when the index is out of range, a lookup that returns null when the
/// key is absent. Around such a call codegen otherwise emits the whole
/// apparatus: the boxed result, the exception poll, the branch that consumes it.
/// A caller that proves the predicate false at the site needs none of it.
///
/// # Why four states and not a set membership
///
/// A boolean "is this call discharged" cannot tell *why* a call is not
/// discharged, and the two reasons are opposites. A callee that cannot fault at
/// all and a callee whose discharge proof failed both sit outside a
/// discharged-calls set, both emit the same code, and a dump cannot separate
/// them — so a regression that silently stops discharging anything reads exactly
/// like a program of non-faulting calls.
///
/// # Which way "conservative" runs
///
/// [`CallFaultDisposition::MayFault`] is fail-closed: it emits the full fault
/// path. It protects against skipping a bounds branch on an access nothing
/// proved in range, and it costs the box, the poll and the branch. A wrongly
/// discharged call is an out-of-bounds access with no trap, so only a pass
/// holding the proof may write a discharged variant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum CallFaultDisposition {
    /// Nothing is proven about the callee's fault predicate at this site, so it
    /// may hold. The full fault path is emitted — the default, and what an
    /// un-run analysis leaves behind.
    #[default]
    MayFault,
    /// A guard that syntactically dominates this call already establishes the
    /// negation of the fault predicate.
    DischargedByDominatingGuard,
    /// The relational engine discharged the predicate through a difference
    /// relation no dominating guard states — a bound carried by an enclosing
    /// loop, or a precondition every caller of this frame guarantees.
    DischargedByRelation,
    /// The callee has no fault to discharge: it cannot throw, cannot return
    /// null, and cannot trap. Nothing was proven at the site, because nothing
    /// needed to be.
    CannotFault,
}

impl CallFaultDisposition {
    /// Whether codegen must emit the callee's fault apparatus at this site.
    ///
    /// True only for [`CallFaultDisposition::MayFault`]: the two discharged
    /// variants proved the predicate false, and [`CallFaultDisposition::CannotFault`]
    /// has no predicate.
    pub fn emits_fault_path(self) -> bool {
        matches!(self, CallFaultDisposition::MayFault)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_call_fault_disposition_default_emits_the_fault_path() {
        // Fail-closed: a missing proof costs the box, the poll and the branch,
        // and never a bound.
        let d = CallFaultDisposition::default();
        assert_eq!(d, CallFaultDisposition::MayFault);
        assert!(d.emits_fault_path());
    }

    #[test]
    fn test_call_fault_disposition_cannot_fault_is_distinct_from_discharged() {
        // The whole point of the four-state form: "no fault exists" and "the
        // fault was proven dead here" emit the same code for opposite reasons.
        assert_ne!(
            CallFaultDisposition::CannotFault,
            CallFaultDisposition::DischargedByRelation
        );
        assert!(!CallFaultDisposition::CannotFault.emits_fault_path());
        assert!(!CallFaultDisposition::DischargedByRelation.emits_fault_path());
    }

    #[test]
    fn test_call_fault_disposition_round_trips_through_bincode() {
        let cfg = bincode::config::standard();
        for d in [
            CallFaultDisposition::MayFault,
            CallFaultDisposition::DischargedByDominatingGuard,
            CallFaultDisposition::DischargedByRelation,
            CallFaultDisposition::CannotFault,
        ] {
            let bytes = bincode::serde::encode_to_vec(d, cfg).expect("encode");
            let (back, _): (CallFaultDisposition, usize) =
                bincode::serde::decode_from_slice(&bytes, cfg).expect("decode");
            assert_eq!(back, d);
        }
    }
}
