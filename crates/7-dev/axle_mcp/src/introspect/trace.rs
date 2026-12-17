//! `axle_trace` — the path the compiler took, and what it concluded on the way.
//!
//! Two records already exist and had never been joined. The profiler knows
//! which passes ran, in what order, and for how long — it is threaded end to
//! end through `AnalyzeOptions::with_profiler` and needed no new code. The
//! decision journal knows what each pass concluded and refused. Separately they
//! answer "what ran" and "what was decided"; together they answer the question
//! a reader actually has, which is *where in the pipeline did my program stop
//! being optimised*.
//!
//! The join is the pass label: `PassId`, the schedule row and a journal record
//! all spell a pass the same way, deliberately, so one name serves everywhere.
//!
//! Output is the ordered pipeline with a verdict tally per pass — never the
//! per-site records, which is what `axle_why` is for. A pass that decided
//! nothing still appears: "ran and concluded nothing" is an answer, and it is
//! the one that distinguishes a pass that declined everywhere from a pass that
//! never saw the shape at all.

use serde_json::json;

use axle_common::Profiler;

use axle_sema_decisions::{Blocker, Decision, Outcome, Subject};

use crate::envelope::{Envelope, Verdict};
use crate::introspect::Budget;

/// What a pass did to the program, as the generic observer saw it.
///
/// Distinct from the per-site tallies beside it: a pass can decline at every
/// site it looked at and still have changed the program elsewhere, and a pass
/// nobody instrumented reports this and nothing else.
#[derive(Clone, Copy)]
enum Effect {
    Changed,
    Unchanged,
    GatedOut,
    Unreported,
}

impl Effect {
    fn label(self) -> &'static str {
        match self {
            Effect::Changed => "changed something",
            Effect::Unchanged => "ran, changed nothing",
            Effect::GatedOut => "gated out",
            // A schedule row that files no effect at all is a lowering phase,
            // not a pass — saying "unchanged" for it would claim an
            // observation that was never made.
            Effect::Unreported => "not observed",
        }
    }
}

/// One row of the pipeline: a pass, when it ran, what it cost, what it decided.
struct Row {
    seq: usize,
    pass: String,
    micros: u128,
    effect: Effect,
    applied: usize,
    declined: usize,
}

/// Tally one pass's records: its effect, and its per-site verdicts apart from
/// it. One walk of the log per pass rather than two filters, and the two tiers
/// counted separately — folding the effect verdict into the per-site totals
/// gives every pass in the schedule one phantom decision it never took.
fn tally(log: &[Decision], pass: &str) -> (Effect, usize, usize) {
    let mut effect = Effect::Unreported;
    let (mut applied, mut declined) = (0, 0);
    for d in log.iter().filter(|d| d.pass == pass) {
        match (d.subject == Subject::PassEffect, d.outcome) {
            (true, Outcome::Applied(_) | Outcome::PassChangedProgram) => {
                effect = Effect::Changed;
            }
            (true, Outcome::Declined(Blocker::PassGatedOut)) => effect = Effect::GatedOut,
            (true, Outcome::Declined(_)) => effect = Effect::Unchanged,
            (false, o) if o.applied() => applied += 1,
            (false, _) => declined += 1,
        }
    }
    (effect, applied, declined)
}

/// Join the profiler's ordered samples with the journal's verdicts.
pub fn render(prof: &Profiler, log: &[Decision], filter: &str, budget: &Budget) -> Envelope {
    let want = filter.trim();
    let mut rows: Vec<Row> = prof
        .samples()
        .into_iter()
        .enumerate()
        .map(|(seq, s)| {
            let (effect, applied, declined) = tally(log, s.name);
            Row {
                seq,
                pass: s.name.to_string(),
                micros: s.dur.as_micros(),
                effect,
                applied,
                declined,
            }
        })
        .collect();

    if !want.is_empty() && want != "*" {
        rows.retain(|r| r.pass.contains(want));
    }
    if rows.is_empty() {
        return Envelope::new(Verdict::Empty, format!("no pass matched `{want}`"));
    }

    let deciding = rows.iter().filter(|r| r.applied + r.declined > 0).count();
    let inert = rows
        .iter()
        .filter(|r| matches!(r.effect, Effect::Unchanged))
        .count();
    let shown: Vec<_> = rows
        .iter()
        .take(budget.grep_max)
        .map(|r| {
            json!({
                "seq": r.seq,
                "pass": r.pass,
                "micros": r.micros,
                "effect": r.effect.label(),
                "applied": r.applied,
                "declined": r.declined,
            })
        })
        .collect();

    Envelope::pass(format!(
        "{} pass(es) ran, {inert} changed nothing, {deciding} reported per-site verdicts",
        rows.len()
    ))
    .with_data(json!({ "pipeline": shown }))
    .truncated(rows.len() > budget.grep_max)
}
