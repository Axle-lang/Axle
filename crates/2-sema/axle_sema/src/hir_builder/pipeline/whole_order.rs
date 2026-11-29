//! The whole pipeline's order, checked once across all four tables.
//!
//! # Why a per-table check is not enough
//!
//! `Pipeline::try_new` validates one table, which answers everything about the
//! edges inside it and nothing about the tier rules — because those are
//! **global**. "No optional pass runs before a verifier" says nothing inside the
//! pre-check table, which holds no verifier; the verifiers are in the next table
//! along. A per-table check therefore reports OK on exactly the arrangement the
//! rule exists to forbid: an optimisation upstream of every check in the
//! compiler.
//!
//! So the four tables' specs are concatenated **in execution order** and run
//! through the same [`check_order`] walk. Nothing about the drives changes; this
//! is a second reading of the same declarations, at the scope where the tier
//! rules mean something.
//!
//! # What this still cannot see
//!
//! A cross-phase `requires`. `alloc_routing` reads the `unzeroed_alloc` transform's
//! result, `trip_count` the `auto_vectorize` rewrite, `realloc_idiom` the free
//! `drop_insertion` inserted — and each is prose in a row comment, because naming
//! a label from another table in `requires` would make that table fail its own
//! `try_new`. Expressing those needs one table, which needs the two
//! `errors.is_empty()` barriers to become rows.
//!
//! The ten passes the driver calls as statements are outside every table, so they
//! are outside this check too; `tools/watchdogs/check_pass_is_scheduled.sh` is
//! what keeps an eleventh from joining them.

use std::sync::OnceLock;

use axle_sema_kernel::error::KernelError;
use axle_sema_kernel::pass::{check_order, OrderSpec};

use super::checks_schedule;
use crate::hir_analyses::schedule as analyses;
use crate::hir_passes::transforms_schedule as transforms;
use crate::pass::report::report_schedule_error;

/// Every table's rows, in the order the pipeline drives them.
///
/// # Errors
/// Whatever any of the four tables refuses about itself.
fn specs_in_execution_order() -> Result<Vec<OrderSpec>, KernelError> {
    let mut specs = Vec::new();
    specs.extend(transforms::pre_check_order_specs()?);
    specs.extend(checks_schedule::order_specs()?);
    specs.extend(transforms::post_check_order_specs()?);
    specs.extend(analyses::order_specs()?);
    Ok(specs)
}

/// Check the concatenation of all four tables.
///
/// # Errors
/// The first violation, as a [`KernelError`] schedule variant — including the two
/// tier rules, which only have something to say at this scope.
fn validate() -> Result<(), KernelError> {
    check_order(specs_in_execution_order()?)?;
    Ok(())
}

/// The verdict, computed once per process.
///
/// The property is static — the four tables are authored data, so the answer
/// cannot vary between two compilations — but it is checked at run time rather
/// than in a test alone, because a test holds only in a profile that runs tests.
/// Once per process is what makes that affordable: the check builds all four
/// tables, which allocates one boxed pass per row, and paying that on every
/// compilation to re-derive a constant would be a tax with no reader.
fn verdict() -> &'static Result<(), KernelError> {
    static VERDICT: OnceLock<Result<(), KernelError>> = OnceLock::new();
    VERDICT.get_or_init(validate)
}

/// Report a malformed whole-pipeline order into `errors`, if there is one.
///
/// Called from the driver before any table runs. A violation is a
/// table-authoring bug and surfaces as the internal
/// `SemanticError::pass_schedule_invalid`, exactly like the per-table refusals —
/// so the compiler says what is wrong with itself instead of running an order
/// nobody declared.
pub(crate) fn report_if_invalid(errors: &mut Vec<crate::SemanticError>) {
    if let Err(e) = verdict() {
        report_schedule_error(errors, e);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use axle_ast::Span;

    use axle_sema_kernel::pass::{OrderError, PassTier};

    use super::*;
    use crate::SemanticError;

    /// The whole pipeline is well-ordered, tier rules included.
    #[test]
    fn test_whole_pipeline_order_is_valid() {
        assert_eq!(validate(), Ok(()));
    }

    /// And the driver's report is silent on a valid order — the other half of
    /// the same contract, since a reporter that pushed unconditionally would
    /// make every compilation fail with an internal error.
    #[test]
    fn test_report_is_silent_on_a_valid_order() {
        let mut errors = Vec::new();
        report_if_invalid(&mut errors);
        assert!(errors.is_empty(), "{errors:?}");
    }

    /// `peephole_cleanup` synthesises `CmpBinary` nodes (the three-way fold)
    /// whose `signedness` witness only `scalar_signedness` stamps. The
    /// dependency is cross-table, so no `requires` edge can express it (see
    /// the module header) — and the order it needs is a property of the
    /// **tables**, not of a row's position inside one: every transform runs
    /// before every analysis. What this pins is that the two rows still live
    /// in the tables that give them that order, so moving either across a
    /// table boundary, or renaming it, reddens here rather than in a wrong
    /// `sext` a year later.
    #[test]
    fn test_peephole_runs_before_scalar_signedness_stamps() {
        let specs = specs_in_execution_order().expect("the four tables are well-ordered");
        let at = |label: &str| {
            specs
                .iter()
                .position(|s| s.label == label)
                .unwrap_or_else(|| panic!("`{label}` is not a row of any table"))
        };
        assert!(
            at("peephole_cleanup") < at("scalar_signedness"),
            "peephole_cleanup must precede scalar_signedness: the three-way fold \
             leaves its CmpBinary's signedness for the analysis to stamp"
        );
    }

    /// The rows that move code between positions: after any of them a fact true
    /// only at the position it was computed at may no longer hold where the code
    /// stands.
    const MOTION_ROWS: [&str; 3] = ["licm", "cse", "auto_vectorize"];

    /// The rows that write a fact true at a position, from the value flow rather
    /// than from what the program states. Every one reads a converged interval or
    /// a dominating guard, so none may run until the last motion row has.
    const FLOW_FACT_WRITERS: [&str; 7] = [
        "range",
        "bounds_dom",
        "bounds_redundancy",
        "relational",
        "positive_range",
        "nonneg_params",
        "short_trip",
    ];

    fn position_of(specs: &[OrderSpec], label: &str) -> usize {
        specs
            .iter()
            .position(|s| s.label == label)
            .unwrap_or_else(|| panic!("`{label}` is not a row of any table"))
    }

    /// A flow fact is true at the position of the node it stamps, and a motion
    /// row moves nodes: `licm` lifts a `let` into the preheader of a loop that may
    /// never run, so a divisor proven `>= 1` only under `while (d > 0)` would
    /// become a division by zero there. Held as order, so a flow-fact writer
    /// moved ahead of a motion row reddens here.
    #[test]
    fn test_no_flow_fact_writer_runs_before_a_motion_row() {
        let specs = specs_in_execution_order().expect("the four tables are well-ordered");
        let last_motion = MOTION_ROWS
            .iter()
            .map(|label| position_of(&specs, label))
            .max()
            .expect("the motion rows are listed");
        for writer in FLOW_FACT_WRITERS {
            assert!(
                position_of(&specs, writer) > last_motion,
                "`{writer}` writes a flow fact and must run after every motion row"
            );
        }
    }

    /// `division_cannot_trap` reads the guard stamp the `div_guard` row writes, so
    /// a motion row that runs first sees every non-literal division as able to
    /// trap and leaves it where it is.
    #[test]
    fn test_div_guard_runs_before_every_motion_row_and_each_requires_it() {
        let specs = specs_in_execution_order().expect("the four tables are well-ordered");
        let guard_at = position_of(&specs, "div_guard");
        for motion in MOTION_ROWS {
            let at = position_of(&specs, motion);
            assert!(guard_at < at, "div_guard must precede `{motion}`");
            assert!(
                specs[at].requires.contains(&"div_guard"),
                "`{motion}` reads the stamp and must require it"
            );
        }
    }

    /// The same declarations hold the order: a `div_guard` row moved behind any
    /// one motion row is refused by `check_order`, in every build profile. The
    /// other motion rows' edges are cleared so the refusal named is the moved
    /// row's own.
    #[test]
    fn test_check_order_refuses_div_guard_after_each_motion_row() {
        let base = specs_in_execution_order().expect("the four tables are well-ordered");
        for moved_behind in MOTION_ROWS {
            let mut specs = base.clone();
            let guard = specs.remove(position_of(&specs, "div_guard"));
            for spec in specs.iter_mut() {
                if spec.label != moved_behind && MOTION_ROWS.contains(&spec.label) {
                    spec.requires = &[];
                }
            }
            specs.insert(position_of(&specs, moved_behind) + 1, guard);
            assert_eq!(
                check_order(specs),
                Err(OrderError::MissingRequire {
                    pass: moved_behind,
                    missing: "div_guard",
                }),
                "a div_guard row behind `{moved_behind}` must be refused"
            );
        }
    }

    /// `positive_range` folds into the plan `div_guard` wrote, and the two rows
    /// live in different tables, so only the concatenated order can hold it.
    #[test]
    fn test_div_guard_precedes_the_range_proofs_that_fold_into_its_plan() {
        let specs = specs_in_execution_order().expect("the four tables are well-ordered");
        let guard_at = position_of(&specs, "div_guard");
        for folding in ["range", "positive_range"] {
            assert!(
                guard_at < position_of(&specs, folding),
                "`{folding}` must run after div_guard"
            );
        }
    }

    /// The report **appends**. It is called before lowering, into the driver's
    /// own error vector, and a caller that replaced that vector instead of
    /// extending it discarded the verdict — the guard detected the violation,
    /// reported it, and threw it away, so a malformed pipeline order compiled
    /// clean with exit 0. Pinned here because the silent-on-valid test above
    /// passes either way: only a non-empty vector tells the two apart.
    #[test]
    fn test_report_appends_and_keeps_what_the_caller_already_had() {
        let mut errors = vec![SemanticError::pass_schedule_invalid(
            "a diagnostic reported before the order check",
            Span::dummy(),
        )];
        report_if_invalid(&mut errors);
        assert_eq!(
            errors.len(),
            1,
            "the pre-existing diagnostic must survive the report: {errors:?}"
        );
    }

    /// Every label is unique across the four tables.
    ///
    /// Implied by [`validate`] — `check_order` rejects a duplicate — but asserted
    /// on its own because the failure it guards is a silent one: two tables
    /// sharing a label make a journal line, a `--verbose` row and a `requires`
    /// ambiguous, and the pre/post-check halves deliberately run the same passes
    /// twice under *different* labels (`const_fold` / `const_fold_cleanup`) which
    /// is exactly the shape a careless third copy would break.
    #[test]
    fn test_no_label_is_declared_by_two_tables() {
        let specs = specs_in_execution_order().expect("the four tables are well-ordered");
        let mut seen = HashSet::new();
        for spec in &specs {
            assert!(
                seen.insert(spec.label),
                "`{}` is declared by two tables",
                spec.label
            );
        }
    }

    /// The pipeline holds work of every tier.
    ///
    /// Without this, [`validate`] would keep reporting OK on a pipeline that had
    /// quietly stopped classifying anything — the tier rules are vacuous over a
    /// table with no verifier, or with nothing optional, and a green result would
    /// then mean the check found nothing to look at.
    #[test]
    fn test_every_tier_is_represented_so_the_rules_are_not_vacuous() {
        let specs = specs_in_execution_order().expect("the four tables are well-ordered");
        for tier in [PassTier::Verify, PassTier::Lower, PassTier::Optimise] {
            assert!(
                specs.iter().any(|s| s.tier == tier),
                "no {tier:?} row in the whole pipeline, so the tier rules check nothing"
            );
        }
    }
}
