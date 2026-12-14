//! The decision journal's record of each remainder `mersenne_modulo` looked at.
//!
//! Entry: the verdict for one `%` of an integer type, filed under the
//! remainder's node. Exit: one line, the rule a fold was admitted under or the
//! first premise a refusal lacked. An expression that is not an integer `%` was
//! never a candidate and files nothing: reporting one for every node would bury
//! the refusals someone asked for.

use axle_hir_core::ids::HirNodeId;
use axle_hir_core::stamp::Reason;
use axle_interval::{Interval, NEG_INF, POS_INF};

use axle_sema_decisions::{record, Blocker, Decision, Outcome, Subject};

use super::divisor::{DivisorRefusal, MIN_MERSENNE_SHIFT};
use super::verdict::{Admission, Refusal};

const PASS: &str = "mersenne_modulo";

impl Refusal {
    /// File the refusal under the remainder `node`.
    pub(super) fn file(self, node: HirNodeId) {
        record(move || {
            let (blocker, detail) = self.blocker();
            Decision {
                pass: PASS,
                function: None,
                node: Some(node),
                subject: Subject::RemainderFold,
                outcome: Outcome::Declined(blocker),
                detail,
            }
        });
    }

    fn blocker(self) -> (Blocker, String) {
        match self {
            Refusal::OperandTypesDiffer => (
                Blocker::OperandTypesDiffer,
                "the dividend, the operands' unified type and the result are not one integer type"
                    .to_string(),
            ),
            Refusal::DivisorNotLiteral => (
                Blocker::DivisorNotLiteral,
                "the divisor is not an integer literal".to_string(),
            ),
            Refusal::Divisor { literal, kind, why } => match why {
                DivisorRefusal::NotOneLessThanAPowerOfTwo => (
                    Blocker::DivisorNotMersenne,
                    format!("the divisor {literal} is not one less than a power of two"),
                ),
                DivisorRefusal::ShiftBelowMinimum { shift } => (
                    Blocker::DivisorNotMersenne,
                    format!("the divisor {literal} is 2^{shift} - 1, below the smallest worth folding, 2^{MIN_MERSENNE_SHIFT} - 1"),
                ),
                DivisorRefusal::ShiftOutsideWidth { shift } => (
                    Blocker::DivisorShiftOutsideWidth,
                    format!(
                        "the divisor {literal} is 2^{shift} - 1 and the type holds {} bits, so the shift by {shift} is not defined",
                        kind.bits()
                    ),
                ),
            },
            Refusal::DividendRangeNotProven => (
                Blocker::DividendRangeNotProven,
                "`range` recorded no interval for the dividend".to_string(),
            ),
            Refusal::DividendOutsideExactWindow { proven, divisor } => (
                Blocker::DividendOutsideExactWindow,
                format!(
                    "`range` proved the dividend within {}, and the fold is exact on 0 to {} with a sum the type holds",
                    Self::interval_words(proven),
                    divisor.largest_exact_dividend()
                ),
            ),
            Refusal::DividendNotCheapToRepeat { gap } => (
                Blocker::DividendNotCheapToRepeat,
                format!(
                    "the fold evaluates the dividend four times and {}",
                    gap.describe()
                ),
            ),
        }
    }

    fn interval_words(interval: Interval) -> String {
        match interval {
            Interval::Empty => "no value (unreachable)".to_string(),
            Interval::Range { lo, hi } => format!(
                "{} to {}",
                Self::endpoint_words(lo),
                Self::endpoint_words(hi)
            ),
        }
    }

    fn endpoint_words(endpoint: i128) -> String {
        match endpoint {
            NEG_INF => "unbounded below".to_string(),
            POS_INF => "unbounded above".to_string(),
            finite => finite.to_string(),
        }
    }
}

impl Admission {
    /// File the fold of the remainder `node`.
    pub(super) fn file(self, node: HirNodeId) {
        record(move || {
            let proven = Refusal::interval_words(self.proven);
            Decision {
                pass: PASS,
                function: None,
                node: Some(node),
                subject: Subject::RemainderFold,
                outcome: Outcome::Applied(Reason::DividendInsideMersenneWindow),
                detail: format!(
                    "the remainder by {} is the fold (x & M) + (x >> {}) and one conditional subtract: `range` proved the dividend within {proven}",
                    self.divisor.value(),
                    self.divisor.shift(),
                ),
            }
        });
    }
}
