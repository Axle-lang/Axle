//! The decision journal's record of each division the magic-multiply gate weighs.
//!
//! Entry: a [`DivisorVerdict`] and the division it was reached for. Exit: one
//! line per signed `i64` `/` or `%` inside a loop: the rule that earned the
//! stamp, or the first premise the division lacked. A division outside every
//! loop, or of a narrower type, is not a candidate and files nothing: it has no
//! preheader to hoist into, or keeps the hardware instruction for a reason no
//! divisor repairs.

use axle_hir_core::stamp::Reason;

use axle_sema_decisions::{record, Blocker, Decision, Outcome, Subject};

use super::verdict::{DivisionSite, DivisorVerdict, Variance};

const PASS: &str = "loop_invariant_divisor";

impl DivisorVerdict {
    /// File this verdict for the division at `site`.
    pub(super) fn file(self, site: DivisionSite) {
        record(move || {
            let (outcome, detail) = match self {
                DivisorVerdict::Invariant => (
                    Outcome::Applied(Reason::DivisorLoopInvariant),
                    "no enclosing loop assigns the divisor or takes its address, so its magic multiplier is computed once in the preheader"
                        .to_string(),
                ),
                DivisorVerdict::Varies(variance) => (
                    Outcome::Declined(Blocker::DivisorNotLoopInvariant),
                    variance.words().to_string(),
                ),
                DivisorVerdict::TruncatedToIndex => (
                    Outcome::Declined(Blocker::QuotientTruncatedToIndex),
                    "the quotient is truncated to a narrower integer, the array-index idiom the range analysis lowers to an unsigned division"
                        .to_string(),
                ),
            };
            Decision {
                pass: PASS,
                function: Some(site.function),
                node: Some(site.node),
                subject: Subject::DivGuard,
                outcome,
                detail,
            }
        });
    }
}

impl Variance {
    fn words(self) -> &'static str {
        match self {
            Variance::AssignedInLoop => {
                "the divisor is a local an enclosing loop assigns or declares, so it differs between iterations"
            }
            Variance::AddressTaken => {
                "the divisor's address is taken, so it can change through the alias unseen"
            }
            Variance::NotAParameterOrLocal => {
                "the divisor is neither a parameter nor a local, so nothing says it repeats across iterations"
            }
        }
    }
}
