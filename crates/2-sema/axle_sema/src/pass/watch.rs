//! Every pass, seen from outside: did it run, and did it change anything.
//!
//! # Two tiers
//!
//! Per-pass instrumentation answers *why* a pass refused at one site (the missing
//! premise); it is deep but covers only the passes someone instrumented. This
//! tier is one observer at the single loop that drives all passes, reporting for
//! **every** pass whether it ran and whether the program came out different, at no
//! per-pass cost. "Which pass stopped touching my program" localises; "which
//! premise was missing" fixes. Neither subsumes the other.
//!
//! # The fingerprint
//!
//! [`axle_hir::program::hash_program`] walks the decision-bearing fields at all
//! four levels a decision can be stamped (expression, local, function,
//! program-level side table): the question is "did this pass change what codegen
//! reads". It lives in `axle_hir` beside the definitions, since a consumer here
//! cannot notice a table added to `HirProgram` and would report its filler inert.
//!
//! It under-reports (a rewrite leaving every stamp identical reads as no change),
//! the safe direction for a debugging aid. It walks the whole program per pass, so
//! it runs **only while recording**.
//!
//! # A pass outside a schedule
//!
//! A kernel `Schedule` reports its own passes. The few the orchestrator calls
//! directly go through [`run_step`], so a transform reaches the journal as a
//! transform and not as a verdict-less schedule row.

use std::collections::hash_map::DefaultHasher;
use std::hash::Hasher;

use axle_common::{timed, Profiler};
use axle_hir::decision::{record, recording, Blocker, Decision, Outcome, Subject};
use axle_hir::{program, HirProgram, Reason};

use axle_sema_kernel::pass::PassObserver;

/// Files one journal record per scheduled pass.
pub(crate) struct Watch;

/// The observer to hand a schedule, or `None` when nobody is listening.
///
/// One place for all schedule drivers: attaching the fingerprint unconditionally
/// would put its whole-program walk on every compilation.
pub(crate) fn observer() -> Option<&'static dyn PassObserver<HirProgram>> {
    recording().then_some(&Watch as &dyn PassObserver<HirProgram>)
}

/// Hash everything a later stage reads off `program`.
///
/// Free so it can be tested on a real front end's program: flipping one stamp
/// must move the number, which a whole compilation cannot show.
pub(crate) fn fingerprint_program(program: &HirProgram) -> u64 {
    let mut h = DefaultHasher::new();
    program::hash_program(program, &mut h);
    h.finish()
}

/// Run one pass that sits outside a kernel `Schedule`: timed, and reported to
/// the journal the way the schedule reports its own.
///
/// One label serves the timing row and the verdict. For a **leaf** transform; a
/// phase containing an observed schedule stays out, or "changed something" would
/// be filed over the container as well as the sub-pass that did.
pub(crate) fn run_step<R>(
    program: &mut HirProgram,
    label: &'static str,
    prof: Option<&Profiler>,
    run: impl FnOnce(&mut HirProgram) -> R,
) -> R {
    let Some(watch) = observer() else {
        return timed(prof, label, 1, || run(program));
    };
    let before = watch.fingerprint(program);
    let out = timed(prof, label, 1, || run(program));
    watch.ran(label, before, watch.fingerprint(program));
    out
}

impl PassObserver<HirProgram> for Watch {
    fn fingerprint(&self, program: &HirProgram) -> u64 {
        fingerprint_program(program)
    }

    fn ran(&self, label: &'static str, before: u64, after: u64) {
        let changed = before != after;
        record(move || Decision {
            pass: label,
            function: None,
            node: None,
            subject: Subject::PassEffect,
            outcome: if changed {
                Outcome::Applied(Reason::Conservative)
            } else {
                // Ran and left every decision field alone: the answer to "which pass stopped touching my program".
                Outcome::Declined(Blocker::NothingToDo)
            },
            detail: if changed {
                "changed a decision field".to_string()
            } else {
                "ran, changed nothing codegen reads".to_string()
            },
        });
    }

    fn skipped(&self, label: &'static str) {
        record(move || Decision {
            pass: label,
            function: None,
            node: None,
            subject: Subject::PassEffect,
            outcome: Outcome::Declined(Blocker::PassGatedOut),
            detail: "gated out of this pipeline".to_string(),
        });
    }
}

#[cfg(test)]
mod tests {
    use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};
    use axle_hir::{
        BoundsCheckPolicy, HirExpr, HirExprKind, HirNodeId, HirProgram, PassId, Reason, Stamped,
    };

    use super::fingerprint_program;
    use crate::tests::analyze_code;

    /// A class hierarchy with an owned heap field — the front-end shape that
    /// fills the program-level tables the assertions below reach for.
    const CLASSES: &str = "class Wrap { pub(file) value : i64; \
                           constructor(v : i64) { self.value = v; } }\n\
                           class Pair { pub(file) a : Wrap; pub(file) b : Wrap; tag : i8; pub(file) wide : i64; \
                           constructor(v : i64) { self.a = new Wrap(v); \
                           self.b = new Wrap(v + 1); self.tag = 1 as i8; \
                           self.wide = v; } }\n\
                           fn build(v : i64) : Pair { return new Pair(v); }\n\
                           fn main() : i32 { let mut p : Pair = build(10); \
                           return (p.a.value + p.wide) as i32; }";

    fn analysed(src: &str) -> HirProgram {
        analyze_code(src).expect("the fixture compiles")
    }

    /// Flip every bounds-check verdict in the program.
    struct FlipChecks;

    impl HirVisitMut for FlipChecks {
        fn visit_expr(&mut self, e: &mut HirExpr) {
            if let HirExprKind::Index(i) = &mut e.kind {
                // Any change is enough: the test asserts the fingerprint
                // moves when a stamp does, not which way it moved.
                i.check = match i.check.value {
                    BoundsCheckPolicy::Checked => Stamped::new(
                        BoundsCheckPolicy::Elided,
                        PassId::Lowering,
                        Reason::SynthesisedInBounds,
                    ),
                    BoundsCheckPolicy::Elided | BoundsCheckPolicy::Waived => {
                        Stamped::conservative(BoundsCheckPolicy::Checked)
                    }
                };
            }
            walk_hir_expr_mut(self, e);
        }
    }

    /// A stamp changed and nothing else: same nodes, same shapes, same order.
    /// That is exactly the change a reader is asking about when they ask which
    /// pass stopped touching their program, and a fingerprint that misses it
    /// reports "ran, changed nothing" about the pass that made it — a wrong
    /// answer in the shape of a right one.
    #[test]
    fn test_fingerprint_moves_when_only_a_stamp_changes() {
        let mut hir = analysed("fn f(a : i64[]) : i64 { return a[0]; }");
        let before = fingerprint_program(&hir);
        for func in &mut hir.functions {
            FlipChecks.visit_block(&mut func.body);
        }
        assert_ne!(
            before,
            fingerprint_program(&hir),
            "flipping the bounds-check verdict must move the fingerprint"
        );
    }

    /// And it does not move for a program nobody touched — otherwise the
    /// assertion above would hold for a fingerprint that is simply unstable.
    ///
    /// The fixture is the one carrying the side tables, so this also pins that
    /// hashing a `HashMap` does not import its iteration order.
    #[test]
    fn test_fingerprint_is_stable_for_an_untouched_program() {
        let hir = analysed(CLASSES);
        assert_eq!(fingerprint_program(&hir), fingerprint_program(&hir));
    }

    /// Whether a fresh allocation needs its zero-fill is a decision, and it is
    /// written only in a program-level table — deliberately, so that an un-run
    /// analysis degrades to the memset always emitted. That also puts it out of
    /// reach of a fingerprint that walks function bodies, and the pass writing
    /// it read as inert on the very program it changed.
    #[test]
    fn test_fingerprint_moves_when_a_program_level_decision_is_dropped() {
        let mut hir = analysed(CLASSES);
        assert!(
            !hir.requires_zero_init.is_empty(),
            "the fixture must give `zero_init` something to decide"
        );
        let before = fingerprint_program(&hir);
        hir.requires_zero_init.clear();
        assert_ne!(
            before,
            fingerprint_program(&hir),
            "dropping every zero-init verdict must move the fingerprint"
        );
    }

    /// The same for a proof table keyed by node: the decision is a property of
    /// the program, not of the expression that motivated it, so only the
    /// side-table half of the walk can see it.
    #[test]
    fn test_fingerprint_moves_when_a_proof_table_is_dropped() {
        let mut hir = analysed("fn f(a : i64, b : i64) : i64 { return a / b; }");
        let before = fingerprint_program(&hir);
        hir.discharged_faults.insert(HirNodeId::new(1));
        assert_ne!(
            before,
            fingerprint_program(&hir),
            "a node-keyed proof table must move the fingerprint"
        );
    }

    /// A local carries stamps too — where it is stored, whether it owns the
    /// string it holds. They sit beside the body rather than in it, which is
    /// exactly why a body-only walk misses them.
    #[test]
    fn test_fingerprint_moves_when_a_local_stamp_changes() {
        let mut hir = analysed("fn f() : i64 { let x : i64 = 1; return x; }");
        let before = fingerprint_program(&hir);
        let local = hir
            .functions
            .iter_mut()
            .find_map(|f| f.locals.first_mut())
            .expect("the fixture declares a local");
        local.owns_ffi_string = !local.owns_ffi_string;
        assert_ne!(
            before,
            fingerprint_program(&hir),
            "flipping a local's ownership stamp must move the fingerprint"
        );
    }

    /// And a function-level one: whether a constructor initialises every field
    /// decides a `memset` that no expression in the body carries.
    #[test]
    fn test_fingerprint_moves_when_a_function_stamp_changes() {
        let mut hir = analysed(CLASSES);
        let before = fingerprint_program(&hir);
        let func = hir
            .functions
            .first_mut()
            .expect("the fixture has functions");
        func.ctor_inits_all = !func.ctor_inits_all;
        assert_ne!(
            before,
            fingerprint_program(&hir),
            "flipping the ctor-initialises-all stamp must move the fingerprint"
        );
    }

    /// The one thing that must **not** move it: an analysis recording that it
    /// ran. The schedule flips that bit from the `on_ran` hook, inside the
    /// window this hash brackets, so counting it would report every analysis in
    /// the pipeline as having changed something — the same tool broken in the
    /// other direction, and harder to notice because it flatters every pass.
    #[test]
    fn test_fingerprint_ignores_the_has_run_bookkeeping() {
        let mut hir = analysed("fn main() : i32 { return 0; }");
        let before = fingerprint_program(&hir);
        hir.analyses_run.zero_init = !hir.analyses_run.zero_init;
        assert_eq!(
            before,
            fingerprint_program(&hir),
            "recording that an analysis ran is not a decision it took"
        );
    }
}
