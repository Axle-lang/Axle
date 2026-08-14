//! Every pass, seen from outside: did it run, and did it change anything.
//!
//! # The two tiers, and why both exist
//!
//! Per-pass instrumentation answers *why* a pass refused at one site — the
//! missing premise, named. It is the deep answer and it costs a hook at each
//! decision point, so it will always cover the passes someone bothered to
//! instrument and no others.
//!
//! This is the other tier: one observer, at the single loop that drives all
//! seventy passes, reporting for **every one of them** whether it ran and
//! whether the program came out different. It costs nothing per pass because it
//! touches none of them.
//!
//! Neither subsumes the other. "Which pass stopped touching my program" is
//! usually enough to localise a problem, and it is total. "Which premise was
//! missing" is what fixes it, and it is deep. Reporting only the second would
//! leave fifty-nine passes silent; reporting only the first would say a pass
//! did nothing without ever saying why.
//!
//! # The fingerprint
//!
//! A walk over the decision-bearing fields, not a deep structural hash: the
//! question is "did this pass change what codegen will read", and those fields
//! are exactly what codegen reads. It under-reports — a rewrite that leaves
//! every stamp identical reads as no change — and that is the safe direction
//! for a debugging aid, which must not claim an effect that did not happen.
//!
//! It walks the whole program per pass, so it runs **only while recording**.

use axle_hir::decision::fields::for_each;
use axle_hir::decision::{record, recording, Blocker, Decision, Outcome, Subject};
use axle_hir::visitor::{walk_hir_expr, HirVisit};
use axle_hir::{HirExpr, HirProgram, Reason};
use axle_sema_kernel::pass::PassObserver;
use std::hash::{Hash, Hasher};

/// Files one journal record per scheduled pass.
pub(crate) struct Watch;

/// The observer to hand a schedule, or `None` when nobody is listening.
///
/// One place rather than one per schedule driver: the fingerprint walks the
/// whole program per pass, so attaching it unconditionally would put that cost
/// on every compilation. Three drivers repeating the same `recording()` test
/// is three places for one of them to stop asking.
pub(crate) fn observer() -> Option<&'static dyn PassObserver<HirProgram>> {
    recording().then_some(&Watch as &dyn PassObserver<HirProgram>)
}

/// Hash everything a later stage reads off `program`.
///
/// Free rather than inlined into the observer so it can be tested against a
/// program a real front end produced: the property that matters is that
/// flipping one stamp moves this number, and asserting it through a whole
/// compilation would only show that *some* pass changed *something*.
pub(crate) fn fingerprint_program(program: &HirProgram) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    let mut f = Fingerprint { hasher: &mut h };
    for func in &program.functions {
        func.name.hash(f.hasher);
        func.may_throw.hash(f.hasher);
        func.uses_arena.hash(f.hasher);
        format!("{:?}", func.inline_hint).hash(f.hasher);
        f.visit_block(&func.body);
    }
    h.finish()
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
                // Ran, looked at the whole program, left every decision field
                // as it found it. Not a failure — most passes do this most of
                // the time — but it is the answer to "which pass stopped
                // touching my program", and it had none.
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

/// Hashes the fields codegen reads. The field set itself is
/// [`axle_hir::decision::fields`] — shared with the annotated dump, so a stamp
/// added there cannot leave this blind to the pass that writes it.
struct Fingerprint<'a> {
    hasher: &'a mut std::collections::hash_map::DefaultHasher,
}

impl HirVisit for Fingerprint<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        for_each(expr, |field| {
            field.name.hash(self.hasher);
            field.value.hash(self.hasher);
            // The provenance too: a field re-proved by a different pass under a
            // different rule is the same value reached a different way, and a
            // reader asking which pass changed something wants that reported.
            field.provenance.hash(self.hasher);
        });
        // The shape itself, so a rewrite that adds or removes nodes registers
        // even when every stamp on the survivors is unchanged.
        std::mem::discriminant(&expr.kind).hash(self.hasher);
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use crate::hir_analyses::pass_watch::fingerprint_program;
    use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};
    use axle_hir::{BoundsCheckPolicy, HirExpr, HirExprKind};

    /// Flip every bounds-check verdict in the program.
    struct FlipChecks;

    impl HirVisitMut for FlipChecks {
        fn visit_expr(&mut self, e: &mut HirExpr) {
            if let HirExprKind::Index(i) = &mut e.kind {
                i.check = match i.check {
                    BoundsCheckPolicy::Checked => BoundsCheckPolicy::Elided,
                    BoundsCheckPolicy::Elided => BoundsCheckPolicy::Checked,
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
        let src = "fn f(a : i64[]) : i64 { return a[0]; }";
        let mut hir = crate::tests::analyze_code(src).expect("the fixture compiles");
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
    #[test]
    fn test_fingerprint_is_stable_for_an_untouched_program() {
        let src = "fn f(a : i64[]) : i64 { return a[0]; }";
        let hir = crate::tests::analyze_code(src).expect("the fixture compiles");
        assert_eq!(fingerprint_program(&hir), fingerprint_program(&hir));
    }
}
