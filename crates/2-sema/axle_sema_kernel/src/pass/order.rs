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
//! On top of the three edges, each entry declares a [`PassTier`] — what it is
//! permitted to do to the unit — and the same walk enforces the two rules
//! stated over that axis ([`PassTier::Optimise`]): an optional pass never runs
//! before a verifier, and nothing mandatory depends on an optional pass.
//!
//! Those two together are what make an optional pass genuinely removable,
//! rather than removable in principle.
//!
//! # Entry / exit invariants
//!
//! Validation never reorders: order is authored, not inferred, and a table
//! that does not satisfy its own declaration is refused rather than repaired.
//!
//! The direction of that conservativity: a refusal costs a build failure at a
//! table-authoring site, while accepting the table would cost a pass reading a
//! fact that was never produced (or that a later pass has already destroyed) —
//! a wrong answer with no diagnostic. Refusing is the cheap failure.
//!
//! Language-agnostic (L0, R-09): a label is an opaque `&'static str`.

use std::collections::HashMap;
use std::fmt;

/// What a scheduled pass is permitted to do to the unit.
///
/// # Why this is an ordering concern
///
/// A table that mixes mandatory work with optional work has no way to say which
/// is which, so two questions become unanswerable: *does this configuration
/// still produce a correct unit* and *what did that optional pass buy*. Both
/// need the distinction to be declared, and both are properties of a pass's
/// **position** relative to the others — which is why the tier is validated
/// here, beside the three edges, and not left as a comment on the row.
///
/// # The two rules, and the direction each protects
///
/// - **No [`Optimise`](Self::Optimise) row may precede a [`Verify`](Self::Verify)
///   row.** A verifier reports on the unit as it was authored. One that runs
///   downstream of an optional rewrite reports on a unit the configuration
///   produced, so the set of units it accepts becomes a function of which
///   optional passes were enabled — and no report can tell you that happened.
/// - **No [`Verify`](Self::Verify) or [`Lower`](Self::Lower) row may `requires`
///   an [`Optimise`](Self::Optimise) row.** This is what removability *means*:
///   if mandatory work reads what an optional pass produced, disabling that pass
///   does not lose an optimisation, it loses a fact something needed.
///
/// Both refusals cost a build failure at a table-authoring site. Accepting
/// either would cost a configuration that silently computes something different
/// — the expensive direction, since nothing downstream can detect it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PassTier {
    /// Reads the unit, reports into the sink, rewrites nothing.
    Verify,
    /// Rewrites the unit, and runs in every configuration: the unit is not
    /// correct without it. Also the tier of a pass whose output some other
    /// mandatory pass reads — that dependency is what makes it mandatory,
    /// whatever the pass itself would be called.
    Lower,
    /// Rewrites the unit, and is removable: with the row absent the result is
    /// still correct and every [`Verify`](Self::Verify) row reports the same
    /// thing. A pass that cannot claim that is [`Lower`](Self::Lower).
    Optimise,
}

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
    /// What this entry is permitted to do to the unit — the axis the two tier
    /// rules on [`PassTier`] are stated over.
    pub tier: PassTier,
    /// Labels that must be available before this entry runs.
    pub requires: &'static [&'static str],
    /// Labels this entry makes available in addition to its own `label` —
    /// typically the contents of a sub-schedule it wraps.
    ///
    /// They inherit this entry's `tier`: a wrapper's contents are exactly as
    /// optional as the wrapper, so burying an optional pass inside one cannot
    /// launder it into a dependency something mandatory may read.
    pub provides: &'static [&'static str],
    /// Labels that must **not** have run before this entry.
    pub forbids: &'static [&'static str],
}

impl OrderSpec {
    /// A spec carrying only positive preconditions — no sub-schedule to
    /// re-export, no pass it must precede.
    ///
    /// The tier is [`PassTier::Lower`], the one tier neither rule constrains: a
    /// caller that has not classified its rows declares them all mandatory,
    /// which is what an unclassified table already is. Naming a tier is how a
    /// row opts *into* being checked, so the default cannot be `Optimise` —
    /// that would assert removability nobody claimed.
    pub fn requiring(label: &'static str, requires: &'static [&'static str]) -> Self {
        Self {
            label,
            tier: PassTier::Lower,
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
    /// A [`PassTier::Verify`] entry runs downstream of a [`PassTier::Optimise`]
    /// one, so what it reports depends on whether that optional pass was
    /// enabled.
    OptimiseBeforeVerify {
        /// The verifier that would read a rewritten unit.
        verify: &'static str,
        /// The earliest optional pass that runs before it.
        optimise: &'static str,
    },
    /// A [`PassTier::Verify`] or [`PassTier::Lower`] entry declares a
    /// `requires` on a [`PassTier::Optimise`] one. Mandatory work cannot depend
    /// on optional work: either the dependency is real — and the required pass
    /// is [`PassTier::Lower`], whatever it is called — or it is not a
    /// `requires`.
    RequiresOptionalPass {
        /// The mandatory pass with the dependency.
        pass: &'static str,
        /// The optional label it names.
        optional: &'static str,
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
            OrderError::OptimiseBeforeVerify { verify, optimise } => write!(
                f,
                "verifier `{verify}` runs after the optional pass `{optimise}`, so what it \
                 reports depends on whether that pass is enabled"
            ),
            OrderError::RequiresOptionalPass { pass, optional } => write!(
                f,
                "mandatory pass `{pass}` requires `{optional}`, which is optional — either \
                 `{optional}` is mandatory, or this is not a `requires`"
            ),
        }
    }
}

impl std::error::Error for OrderError {}

/// Walk a table in run order and refuse the first violation.
///
/// At each entry, in this order: `requires` are checked against what is
/// available — for presence, and for the tier of what they name — `forbids` are
/// checked against the same set **before** the entry joins it (so an entry does
/// not forbid itself), the entry's own tier rule is checked, the label is
/// inserted, and only then do the entry's `provides` join. A duplicate label
/// therefore refuses *before* its `provides` are recorded — a rejected entry
/// contributes nothing to the entries behind it. A provided label that is
/// already available is the same duplicate.
///
/// What is available is a label → [`PassTier`] map rather than a set, because
/// the two tier rules ask about the tier of a label that already ran, and a
/// second pass over the table would have to hold it anyway.
///
/// # Errors
/// The first violation found, as one of the [`OrderError`] variants.
pub fn check_order(specs: impl IntoIterator<Item = OrderSpec>) -> Result<(), OrderError> {
    let mut seen: HashMap<&'static str, PassTier> = HashMap::new();

    // The earliest optional pass to run. Remembered rather than recomputed so a
    // verifier found downstream of one can name it — "some optional pass ran
    // before you" sends a reader back through the whole table.
    let mut first_optimise: Option<&'static str> = None;
    for spec in specs {
        for &req in spec.requires {
            match seen.get(req) {
                None => {
                    return Err(OrderError::MissingRequire {
                        pass: spec.label,
                        missing: req,
                    })
                }
                Some(PassTier::Optimise) if spec.tier != PassTier::Optimise => {
                    return Err(OrderError::RequiresOptionalPass {
                        pass: spec.label,
                        optional: req,
                    })
                }
                Some(_) => {}
            }
        }
        for &forb in spec.forbids {
            if seen.contains_key(forb) {
                return Err(OrderError::ForbiddenPredecessor {
                    pass: spec.label,
                    ran: forb,
                });
            }
        }
        if spec.tier == PassTier::Verify {
            if let Some(optimise) = first_optimise {
                return Err(OrderError::OptimiseBeforeVerify {
                    verify: spec.label,
                    optimise,
                });
            }
        }

        // The label is the entry id; a duplicate makes `requires` resolution
        // ambiguous, so reject before recording anything further.
        if seen.insert(spec.label, spec.tier).is_some() {
            return Err(OrderError::DuplicateLabel { label: spec.label });
        }
        for &provided in spec.provides {
            // A provided label that is already available is ambiguous for the
            // same reason a duplicate entry label is, and re-tiering it would
            // make the verdict depend on which entry came first.
            if seen.insert(provided, spec.tier).is_some() {
                return Err(OrderError::DuplicateLabel { label: provided });
            }
        }
        if spec.tier == PassTier::Optimise && first_optimise.is_none() {
            first_optimise = Some(spec.label);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A spec with the three edges spelled out and the neutral
    /// [`PassTier::Lower`] tier — the shape the edge tests want, where the tier
    /// rules must stay silent.
    fn spec(
        label: &'static str,
        requires: &'static [&'static str],
        provides: &'static [&'static str],
        forbids: &'static [&'static str],
    ) -> OrderSpec {
        tiered(label, PassTier::Lower, requires, provides, forbids)
    }

    /// A spec with an explicit tier, for the two tier rules.
    fn tiered(
        label: &'static str,
        tier: PassTier,
        requires: &'static [&'static str],
        provides: &'static [&'static str],
        forbids: &'static [&'static str],
    ) -> OrderSpec {
        OrderSpec {
            label,
            tier,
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
        // containing "unzeroed_alloc", and "analyses" depends on that inner
        // pass across the phase boundary.
        assert_eq!(
            check_order([
                spec("post_check", &[], &["unzeroed_alloc"], &[]),
                OrderSpec::requiring("analyses", &["unzeroed_alloc"]),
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
                OrderSpec::requiring("analyses", &["unzeroed_alloc"]),
                spec("post_check", &[], &["unzeroed_alloc"], &[]),
            ]),
            Err(OrderError::MissingRequire {
                pass: "analyses",
                missing: "unzeroed_alloc"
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

    // ── the tier rules ───────────────────────────────────────────────

    #[test]
    fn test_check_order_rejects_an_optional_pass_before_a_verifier() {
        assert_eq!(
            check_order([
                tiered("fold", PassTier::Optimise, &[], &[], &[]),
                tiered("check", PassTier::Verify, &[], &[], &[]),
            ]),
            Err(OrderError::OptimiseBeforeVerify {
                verify: "check",
                optimise: "fold"
            })
        );
    }

    #[test]
    fn test_check_order_accepts_a_verifier_before_every_optional_pass() {
        // The accepting twin of the rejection above: the same two entries in
        // the order the rule exists to produce.
        assert_eq!(
            check_order([
                tiered("check", PassTier::Verify, &[], &[], &[]),
                tiered("fold", PassTier::Optimise, &[], &[], &[]),
            ]),
            Ok(())
        );
    }

    #[test]
    fn test_check_order_accepts_a_mandatory_rewrite_before_a_verifier() {
        // Only the *optional* tier is kept out of the pre-verify window. A
        // mandatory rewrite establishes the shape the verifier is specified
        // against, which is why it may — and must — run first.
        assert_eq!(
            check_order([
                tiered("promote", PassTier::Lower, &[], &[], &[]),
                tiered("check", PassTier::Verify, &[], &[], &[]),
            ]),
            Ok(())
        );
    }

    #[test]
    fn test_check_order_names_the_earliest_optional_pass_before_a_verifier() {
        // Two offenders; the report names the first, because that is where the
        // window closed. Naming the last would send a reader to a pass that is
        // merely also downstream.
        assert_eq!(
            check_order([
                tiered("fold", PassTier::Optimise, &[], &[], &[]),
                tiered("peephole", PassTier::Optimise, &[], &[], &[]),
                tiered("check", PassTier::Verify, &[], &[], &[]),
            ]),
            Err(OrderError::OptimiseBeforeVerify {
                verify: "check",
                optimise: "fold"
            })
        );
    }

    #[test]
    fn test_check_order_rejects_an_optional_wrapper_before_a_verifier() {
        // Burying the optional passes inside a wrapper must not disarm the
        // rule: the wrapper carries the tier, so the report names the wrapper —
        // which is the entry a reader would have to move.
        assert_eq!(
            check_order([
                tiered("optimise_phase", PassTier::Optimise, &[], &["fold"], &[]),
                tiered("check", PassTier::Verify, &[], &[], &[]),
            ]),
            Err(OrderError::OptimiseBeforeVerify {
                verify: "check",
                optimise: "optimise_phase"
            })
        );
    }

    #[test]
    fn test_check_order_rejects_a_mandatory_pass_requiring_an_optional_one() {
        assert_eq!(
            check_order([
                tiered("fold", PassTier::Optimise, &[], &[], &[]),
                tiered("drop_insertion", PassTier::Lower, &["fold"], &[], &[]),
            ]),
            Err(OrderError::RequiresOptionalPass {
                pass: "drop_insertion",
                optional: "fold"
            })
        );
    }

    #[test]
    fn test_check_order_accepts_an_optional_pass_requiring_an_optional_one() {
        // The accepting twin: optional work may chain on optional work, because
        // disabling the first disables the second and nothing mandatory notices.
        assert_eq!(
            check_order([
                tiered("licm", PassTier::Optimise, &[], &[], &[]),
                tiered("cse", PassTier::Optimise, &["licm"], &[], &[]),
            ]),
            Ok(())
        );
    }

    #[test]
    fn test_check_order_accepts_an_optional_pass_requiring_a_mandatory_one() {
        assert_eq!(
            check_order([
                tiered("promote", PassTier::Lower, &[], &[], &[]),
                tiered("licm", PassTier::Optimise, &["promote"], &[], &[]),
            ]),
            Ok(())
        );
    }

    #[test]
    fn test_check_order_rejects_a_requires_on_an_optional_label_reached_through_provides() {
        // The laundering case: a label re-exported by an optional wrapper is as
        // optional as the wrapper, so a mandatory pass may not depend on it.
        // The report names the label that was required, which is what the
        // offending row actually spells.
        assert_eq!(
            check_order([
                tiered("optimise_phase", PassTier::Optimise, &[], &["fold"], &[]),
                tiered("drop_insertion", PassTier::Lower, &["fold"], &[], &[]),
            ]),
            Err(OrderError::RequiresOptionalPass {
                pass: "drop_insertion",
                optional: "fold"
            })
        );
    }

    #[test]
    fn test_check_order_tier_rules_are_silent_on_an_unclassified_table() {
        // Every row `OrderSpec::requiring` builds is `Lower`, the one tier
        // neither rule constrains, so a table that has not classified itself is
        // checked on its edges alone. Pinned, because the tier axis must not
        // redden a caller that never named a tier.
        assert_eq!(
            check_order([
                OrderSpec::requiring("a", &[]),
                OrderSpec::requiring("b", &["a"]),
                OrderSpec::requiring("c", &["a", "b"]),
            ]),
            Ok(())
        );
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
        let early = OrderError::OptimiseBeforeVerify {
            verify: "check",
            optimise: "fold",
        }
        .to_string();
        let optional = OrderError::RequiresOptionalPass {
            pass: "drop_insertion",
            optional: "fold",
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
        assert!(
            early.contains("`check`") && early.contains("`fold`"),
            "{early}"
        );
        assert!(
            optional.contains("`drop_insertion`") && optional.contains("`fold`"),
            "{optional}"
        );
    }

    /// A `'static` label, for tables built at run time. Leaked: a test process
    /// is short-lived and the table needs the `'static` the spec type demands.
    fn leaked_label(text: String) -> &'static str {
        Box::leak(text.into_boxed_str())
    }

    fn leaked_requires(label: &'static str) -> &'static [&'static str] {
        Box::leak(Box::new([label]))
    }

    /// One row per label, each requiring the label before it, so the table is
    /// well ordered. `override_row` replaces one row's requirement.
    fn chain_table(
        labels: &[&'static str],
        override_row: Option<(usize, &'static str)>,
    ) -> Vec<OrderSpec> {
        let mut table = Vec::with_capacity(labels.len());
        for (i, &label) in labels.iter().enumerate() {
            let previous = match override_row {
                Some((row, required)) if row == i => Some(required),
                _ => i.checked_sub(1).map(|p| labels[p]),
            };
            let requires: &'static [&'static str] = match previous {
                Some(required) => leaked_requires(required),
                None => &[],
            };
            table.push(OrderSpec::requiring(label, requires));
        }
        table
    }

    #[test]
    fn test_check_order_refuses_a_pass_that_requires_its_own_label() {
        assert_eq!(
            check_order([OrderSpec::requiring("a", &["a"])]),
            Err(OrderError::MissingRequire {
                pass: "a",
                missing: "a"
            })
        );
    }

    #[test]
    fn test_check_order_refuses_a_requires_cycle_at_its_first_row() {
        assert_eq!(
            check_order([
                OrderSpec::requiring("a", &["b"]),
                OrderSpec::requiring("b", &["a"]),
            ]),
            Err(OrderError::MissingRequire {
                pass: "a",
                missing: "b"
            })
        );
    }

    /// The requires are checked before the entry's own provides join, so a
    /// wrapper cannot satisfy its own precondition by naming it.
    #[test]
    fn test_check_order_does_not_let_an_entry_satisfy_its_own_requires_through_provides() {
        assert_eq!(
            check_order([spec("p", &["x"], &["x"], &[])]),
            Err(OrderError::MissingRequire {
                pass: "p",
                missing: "x"
            })
        );
    }

    /// Forbids are checked before the entry's provides join, so an entry that
    /// names a label both as provided and as forbidden is not its own violation.
    #[test]
    fn test_check_order_does_not_forbid_an_entry_against_its_own_provides() {
        assert_eq!(check_order([spec("p", &[], &["x"], &["x"])]), Ok(()));
    }

    #[test]
    fn test_check_order_refuses_a_verifier_that_requires_an_optional_pass() {
        assert_eq!(
            check_order([
                tiered("fold", PassTier::Optimise, &[], &[], &[]),
                tiered("check", PassTier::Verify, &["fold"], &[], &[]),
            ]),
            Err(OrderError::RequiresOptionalPass {
                pass: "check",
                optional: "fold"
            })
        );
    }

    /// Re-announcing an optional label through a mandatory wrapper must not
    /// lower its tier: a later mandatory pass reading that label would then
    /// depend on an optional rewrite.
    #[test]
    fn test_check_order_a_provides_relabelling_an_optional_label_does_not_launder_it() {
        assert_eq!(
            check_order([
                tiered("fold", PassTier::Optimise, &[], &[], &[]),
                spec("wrap", &[], &["fold"], &[]),
                OrderSpec::requiring("late", &["fold"]),
            ]),
            Err(OrderError::DuplicateLabel { label: "fold" }),
            "a mandatory pass must not come to depend on an optional one by re-export"
        );
    }

    /// Reddens if a provided label already available is re-inserted: the
    /// optional wrapper would re-tier the mandatory `a` to optional and the
    /// table would be accepted or refused by entry order alone.
    #[test]
    fn test_check_order_a_provides_naming_an_available_label_is_a_duplicate() {
        assert_eq!(
            check_order([
                spec("a", &[], &[], &[]),
                tiered("w", PassTier::Optimise, &[], &["a"], &[]),
            ]),
            Err(OrderError::DuplicateLabel { label: "a" })
        );
    }

    #[test]
    fn test_check_order_accepts_a_sixty_four_row_chain_of_requires() {
        const ROWS: usize = 64;
        let labels: Vec<&'static str> = (0..ROWS).map(|i| leaked_label(format!("p{i}"))).collect();
        assert_eq!(check_order(chain_table(&labels, None)), Ok(()));
    }

    #[test]
    fn test_check_order_names_the_row_of_a_late_require_inside_a_long_chain() {
        const ROWS: usize = 64;
        const BAD_ROW: usize = 40;
        let labels: Vec<&'static str> = (0..ROWS).map(|i| leaked_label(format!("p{i}"))).collect();
        assert_eq!(
            check_order(chain_table(&labels, Some((BAD_ROW, labels[ROWS - 1])))),
            Err(OrderError::MissingRequire {
                pass: labels[BAD_ROW],
                missing: labels[ROWS - 1]
            })
        );
    }

    #[test]
    fn test_requiring_builds_a_mandatory_row_with_no_provides_or_forbids() {
        let row = OrderSpec::requiring("a", &["b"]);
        assert_eq!(row.tier, PassTier::Lower);
        assert!(row.provides.is_empty());
        assert!(row.forbids.is_empty());
    }

    #[test]
    fn test_check_order_reports_the_earlier_of_two_missing_requires() {
        assert_eq!(
            check_order([
                OrderSpec::requiring("a", &["x"]),
                OrderSpec::requiring("b", &["y"]),
            ]),
            Err(OrderError::MissingRequire {
                pass: "a",
                missing: "x"
            })
        );
    }
}
