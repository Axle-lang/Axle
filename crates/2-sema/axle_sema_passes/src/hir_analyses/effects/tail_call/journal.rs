//! The decision journal's record of each returned call the tail-call walk reaches.
//!
//! Entry: a [`TailVerdict`] and the site it was reached at. Exit: one line per
//! `return call(...)` the walk descends to: the rule that allowed the `tail`
//! qualifier, or what still needs the frame. A call that is not the
//! payload of a `return` is not a candidate and files nothing, and neither is a
//! `return` the walk does not descend into (a counted `for`, a nested block).

use axle_hir_core::stamp::Reason;

use axle_sema_decisions::{record, Blocker, Decision, Outcome, Subject};

use super::verdict::{FrameNeed, TailSite, TailVerdict};

/// Positions are counted from zero in the verdict and from one in prose.
const FIRST_ARGUMENT_NUMBER: usize = 1;

impl TailVerdict {
    /// File this verdict for the call at `site`.
    pub(super) fn file(self, site: TailSite) {
        record(move || {
            let (outcome, detail) = match self {
                TailVerdict::Tail => (
                    Outcome::Applied(Reason::ReturnedCallTakesOnlyScalars),
                    "every argument is a by-value scalar, so the returned call may carry `tail`"
                        .to_string(),
                ),
                TailVerdict::TailForwarding => (
                    Outcome::Applied(Reason::ReturnedCallTakesNothingFromThisFrame),
                    "every argument is a by-value scalar or this function's own read-only \
                     parameter passed on as the storage it was given, so nothing points into \
                     this frame and the returned call may carry `tail`"
                        .to_string(),
                ),
                TailVerdict::Refused(FrameNeed::Argument { index }) => (
                    Outcome::Declined(Blocker::ArgumentNotByValueScalar),
                    format!(
                        "argument {} of the returned call is not a by-value scalar, so it may point into this frame",
                        index + FIRST_ARGUMENT_NUMBER
                    ),
                ),
                TailVerdict::Refused(FrameNeed::ExceptionCheck) => (
                    Outcome::Declined(Blocker::ReturnedCallMayRaise),
                    "the returned call may raise, and the check that follows it runs in this frame"
                        .to_string(),
                ),
            };
            Decision {
                pass: site.pass,
                function: Some(site.function),
                node: Some(site.call),
                subject: Subject::TailQualifier,
                outcome,
                detail,
            }
        });
    }
}
