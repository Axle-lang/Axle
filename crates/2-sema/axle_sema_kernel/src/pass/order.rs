//! Order validation for a declared pass table — the one algorithm every
//! scheduler in this crate rides.
//!
//! # Role
//!
//! A table is a sequence of [`OrderSpec`]s **in run order**. Validation is a
//! single forward walk: at each entry every `requires` must already be
//! available, no `forbids` may already have run, the label must be new, and
//! the entry's `provides` then join what is available for the entries behind
//! it. Three edge kinds, one pass, no graph:
//!
//! - `requires` — the **positive** precondition: "this label ran earlier".
//! - `forbids` — the **negative** precondition: "this label has *not* run
//!   yet". A positive edge cannot express it, because the constraint is on a
//!   pass that must come *later*, and the fact it protects is destroyed by the
//!   later pass rather than produced by an earlier one.
//! - `provides` — the labels an entry makes available **beyond its own**. An
//!   entry that wraps a sub-schedule names that sub-schedule's labels here, so
//!   a later entry can `requires` on them across the boundary.
//!
//! # Entry / exit invariants
//!
//! Validation never reorders: order is authored, not inferred, and a table
//! that does not satisfy its own declaration is refused rather than repaired.
//! The direction of that conservativity: a refusal costs a build failure at a
//! table-authoring site, while accepting the table would cost a pass reading a
//! fact that was never produced (or that a later pass has already destroyed) —
//! a wrong answer with no diagnostic. Refusing is the cheap failure.
//!
//! Language-agnostic (L0, R-09): a label is an opaque `&'static str`.

use std::collections::HashSet;
use std::fmt;

/// The order-relevant face of one table entry — what an entry declares about
/// its position, with nothing about what it *does*.
///
/// Every scheduler projects its own entry type onto this so the ordering rules
/// live in exactly one walk ([`check_order`]) instead of one copy per
/// scheduler, which is how two schedulers come to disagree about what a
/// well-ordered table is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OrderSpec {
    /// Stable label; doubles as the entry id.
    pub label: &'static str,
    /// Labels that must be available before this entry runs.
    pub requires: &'static [&'static str],
    /// Labels this entry makes available in addition to its own `label` —
    /// typically the contents of a sub-schedule it wraps.
    pub provides: &'static [&'static str],
    /// Labels that must **not** have run before this entry.
    pub forbids: &'static [&'static str],
}

impl OrderSpec {
    /// A spec carrying only positive preconditions — no sub-schedule to
    /// re-export, no pass it must precede.
    pub fn requiring(label: &'static str, requires: &'static [&'static str]) -> Self {
        Self {
            label,
            requires,
            provides: &[],
            forbids: &[],
        }
    }
}

/// A table well-formedness violation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OrderError {
    /// `pass` declares a `requires` on `missing`, but `missing` is not
    /// available earlier in the table (never declared, declared later, or
    /// declared only as a later entry's `provides`).
    MissingRequire {
        /// The pass whose `requires` is unmet.
        pass: &'static str,
        /// The required label that is absent (or declared later).
        missing: &'static str,
    },
    /// Two entries share `label`. The label is the entry id, so a duplicate
    /// makes any `requires` on it ambiguous — a later pass's dependency
    /// could be "satisfied" by the wrong homonym. Rejected outright.
    DuplicateLabel {
        /// The label that appears more than once.
        label: &'static str,
    },
    /// `pass` declares `forbids` on `ran`, and `ran` is already available.
    /// The negative precondition is broken: whatever `pass` reads has already
    /// been rewritten out from under it by `ran`.
    ForbiddenPredecessor {
        /// The pass whose negative precondition is broken.
        pass: &'static str,
        /// The label that must have come later and did not.
        ran: &'static str,
    },
}

impl fmt::Display for OrderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            OrderError::MissingRequire { pass, missing } => write!(
                f,
                "pass `{pass}` requires `{missing}`, which does not run earlier in the schedule"
            ),
            OrderError::DuplicateLabel { label } => {
                write!(f, "pass label `{label}` is declared more than once")
            }
            OrderError::ForbiddenPredecessor { pass, ran } => write!(
                f,
                "pass `{pass}` must run before `{ran}`, which already ran earlier in the schedule"
            ),
        }
    }
}

impl std::error::Error for OrderError {}

/// Walk a table in run order and refuse the first violation.
///
/// At each entry, in this order: `requires` are checked against what is
/// available, `forbids` are checked against the same set **before** the entry
/// joins it (so an entry does not forbid itself), the label is inserted, and
/// only then do the entry's `provides` join. A duplicate label therefore
/// refuses *before* its `provides` are recorded — a rejected entry contributes
/// nothing to the entries behind it.
///
/// # Errors
/// The first violation found, as one of the [`OrderError`] variants.
pub fn check_order(specs: impl IntoIterator<Item = OrderSpec>) -> Result<(), OrderError> {
    let mut seen: HashSet<&'static str> = HashSet::new();
    for spec in specs {
        for &req in spec.requires {
            if !seen.contains(req) {
                return Err(OrderError::MissingRequire {
                    pass: spec.label,
                    missing: req,
                });
            }
        }
        for &forb in spec.forbids {
            if seen.contains(forb) {
                return Err(OrderError::ForbiddenPredecessor {
                    pass: spec.label,
                    ran: forb,
                });
            }
        }
        // The label is the entry id; a duplicate makes `requires` resolution
        // ambiguous, so reject before recording anything further.
        if !seen.insert(spec.label) {
            return Err(OrderError::DuplicateLabel { label: spec.label });
        }
        seen.extend(spec.provides);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(
        label: &'static str,
        requires: &'static [&'static str],
        provides: &'static [&'static str],
        forbids: &'static [&'static str],
    ) -> OrderSpec {
        OrderSpec {
            label,
            requires,
            provides,
            forbids,
        }
    }

    #[test]
    fn test_check_order_accepts_a_table_whose_requires_run_earlier() {
        assert_eq!(
            check_order([
                OrderSpec::requiring("a", &[]),
                OrderSpec::requiring("b", &["a"]),
            ]),
            Ok(())
        );
    }

    #[test]
    fn test_check_order_rejects_a_require_declared_later() {
        assert_eq!(
            check_order([
                OrderSpec::requiring("b", &["a"]),
                OrderSpec::requiring("a", &[]),
            ]),
            Err(OrderError::MissingRequire {
                pass: "b",
                missing: "a"
            })
        );
    }

    #[test]
    fn test_check_order_accepts_a_require_satisfied_by_an_earlier_provides() {
        // The whole point of `provides`: "post_check" wraps a sub-schedule
        // containing "uninit_alloc", and "analyses" depends on that inner
        // pass across the phase boundary.
        assert_eq!(
            check_order([
                spec("post_check", &[], &["uninit_alloc"], &[]),
                OrderSpec::requiring("analyses", &["uninit_alloc"]),
            ]),
            Ok(())
        );
    }

    #[test]
    fn test_check_order_rejects_a_require_only_a_later_provides_would_satisfy() {
        // Same two entries, inverted: the sub-schedule label is not available
        // yet, which is exactly the inter-phase edge that position alone used
        // to hold.
        assert_eq!(
            check_order([
                OrderSpec::requiring("analyses", &["uninit_alloc"]),
                spec("post_check", &[], &["uninit_alloc"], &[]),
            ]),
            Err(OrderError::MissingRequire {
                pass: "analyses",
                missing: "uninit_alloc"
            })
        );
    }

    #[test]
    fn test_check_order_accepts_a_forbids_on_a_label_that_runs_later() {
        // The negative precondition, honoured: the stamping pass runs before
        // the rewrite that would erase the shape it matches on.
        assert_eq!(
            check_order([
                spec("stamp", &[], &[], &["rewrite"]),
                OrderSpec::requiring("rewrite", &[]),
            ]),
            Ok(())
        );
    }

    #[test]
    fn test_check_order_rejects_a_forbidden_predecessor() {
        assert_eq!(
            check_order([
                OrderSpec::requiring("rewrite", &[]),
                spec("stamp", &[], &[], &["rewrite"]),
            ]),
            Err(OrderError::ForbiddenPredecessor {
                pass: "stamp",
                ran: "rewrite"
            })
        );
    }

    #[test]
    fn test_check_order_rejects_a_forbids_on_a_label_reached_through_provides() {
        // A label made available by a wrapper counts as having run: otherwise
        // burying a pass inside a sub-schedule would silently disarm every
        // negative edge pointing at it.
        assert_eq!(
            check_order([
                spec("phase", &[], &["rewrite"], &[]),
                spec("stamp", &[], &[], &["rewrite"]),
            ]),
            Err(OrderError::ForbiddenPredecessor {
                pass: "stamp",
                ran: "rewrite"
            })
        );
    }

    #[test]
    fn test_check_order_does_not_forbid_an_entry_against_its_own_label() {
        // `forbids` is checked before the label joins the available set, so a
        // self-naming entry is not its own violation.
        assert_eq!(check_order([spec("a", &[], &[], &["a"])]), Ok(()));
    }

    #[test]
    fn test_check_order_rejects_a_duplicate_label() {
        assert_eq!(
            check_order([
                OrderSpec::requiring("a", &[]),
                OrderSpec::requiring("a", &[]),
            ]),
            Err(OrderError::DuplicateLabel { label: "a" })
        );
    }

    #[test]
    fn test_check_order_rejects_a_label_already_made_available_by_a_provides() {
        // A wrapper announced "inner"; a real entry then claims the same
        // label. Which one a `requires` on "inner" meant is unanswerable.
        assert_eq!(
            check_order([
                spec("phase", &[], &["inner"], &[]),
                OrderSpec::requiring("inner", &[]),
            ]),
            Err(OrderError::DuplicateLabel { label: "inner" })
        );
    }

    #[test]
    fn test_check_order_does_not_record_the_provides_of_a_duplicate_entry() {
        // The duplicate is refused before its `provides` join, so a rejected
        // entry cannot leave anything behind for the entries after it.
        assert_eq!(
            check_order([
                OrderSpec::requiring("a", &[]),
                spec("a", &[], &["ghost"], &[]),
                OrderSpec::requiring("c", &["ghost"]),
            ]),
            Err(OrderError::DuplicateLabel { label: "a" })
        );
    }

    #[test]
    fn test_check_order_accepts_an_empty_table() {
        assert_eq!(check_order([]), Ok(()));
    }

    #[test]
    fn test_order_error_display_names_the_labels_of_every_variant() {
        let missing = OrderError::MissingRequire {
            pass: "b",
            missing: "a",
        }
        .to_string();
        let dup = OrderError::DuplicateLabel { label: "a" }.to_string();
        let forbidden = OrderError::ForbiddenPredecessor {
            pass: "stamp",
            ran: "rewrite",
        }
        .to_string();
        assert!(
            missing.contains("`b`") && missing.contains("`a`"),
            "{missing}"
        );
        assert!(dup.contains("`a`"), "{dup}");
        assert!(
            forbidden.contains("`stamp`") && forbidden.contains("`rewrite`"),
            "{forbidden}"
        );
    }
}
