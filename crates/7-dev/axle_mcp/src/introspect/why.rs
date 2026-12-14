//! `axle_why` — why the compiler did, or did not, do a thing.
//!
//! Every other introspection tool reports a *state*: this is the HIR, these are
//! the facts, here is the IR. The question that costs hours is a different one,
//! and it has two halves that nothing answered:
//!
//!   * **why did this optimisation not apply here** — an unapplied optimisation
//!     leaves a default value behind, and a default cannot be told from a pass
//!     that never looked;
//!   * **why does this instruction exist** — no debug info, and a label names a
//!     kind of lowering rather than a node.
//!
//! Both are answerable because the compiler records them: the decision
//! journal (`axle_sema_decisions`) keeps `Applied(Reason)` / `Declined(Blocker)`
//! per site, and the lowering attribution (`axle_codegen_lowering::attribution`) keeps
//! which node produced which SSA value. This module compiles *while those
//! recorders are live* and joins the two.
//!
//! It reports conclusions, not dumps: a refusal names the missing premise and
//! what would supply it, because an answer that only restates the question
//! sends the reader back to the pass's source — the trip this exists to save.

use std::collections::{HashMap, HashSet};

use serde_json::json;

use axle_hir_core::ids::{FunctionId, HirNodeId};

use axle_codegen::OptLevel;

use axle_codegen_lowering::attribution;
use axle_codegen_lowering::attribution::{node_for_value, Lowering};
use axle_sema_decisions::{Blocker, Decision, Outcome, Subject};

use crate::compile::Unit;
use crate::envelope::{Envelope, Verdict};
use crate::error_model::ErrorInfo;
use crate::introspect::Budget;

/// Route a `why` query to its target.
pub fn render(unit: &Unit, log: &[Decision], target: &str, budget: &Budget) -> Envelope {
    if target.is_empty() || target == "summary" {
        return summary(log, budget);
    }
    if let Some(subject) = target.strip_prefix("not:") {
        return declined(unit, log, subject, budget);
    }
    if let Some(name) = target.strip_prefix("fn:") {
        return one_function(unit, log, name, budget);
    }
    if let Some(value) = target.strip_prefix("ir:") {
        return from_ir(unit, log, value);
    }
    Envelope::new(
        Verdict::Fail,
        format!(
            "unknown why target `{target}` \
             (expected: summary | not:<subject> | fn:<name> | ir:<ssa-name>)"
        ),
    )
    .with_error(ErrorInfo::tool(
        "E_BAD_MODE",
        format!("unknown why target `{target}`"),
    ))
}

/// One decision, as the caller reads it.
///
/// Both locators are printed, because a verdict scoped to a whole function
/// carries no node and one printed without the other cannot be placed: the
/// reader sees a premise that was missing and nowhere it was missing from.
fn decision_json(unit: &Unit, d: &Decision) -> serde_json::Value {
    let (outcome, why, unblock) = match d.outcome {
        Outcome::Applied(reason) => ("applied", format!("{reason:?}"), None),
        Outcome::PassChangedProgram => ("changed-program", d.detail.clone(), None),
        Outcome::Declined(blocker) => (
            "declined",
            format!("{blocker:?}"),
            Some(blocker.what_would_unblock()),
        ),
    };
    json!({
        "pass": d.pass,
        "subject": d.subject.label(),
        "function": function_name(unit, d),
        "node": d.node.map(|n| n.0),
        "outcome": outcome,
        "why": why,
        "unblocked_by": unblock,
        "detail": d.detail,
    })
}

/// The function a decision was filed against, by name.
///
/// The name and not the `FunctionId`: an id is minted per compilation and no
/// other query takes one, while the name is exactly what `fn:<name>` accepts —
/// so a refusal read here is followed into the next question without a
/// translation step the reader has to invent.
fn function_name<'u>(unit: &'u Unit, d: &Decision) -> Option<&'u str> {
    let id = d.function?;
    unit.hir
        .functions
        .iter()
        .find(|f| f.id == id)
        .map(|f| f.name.as_str())
}

/// How often one pass's question about one subject was answered in each way.
#[derive(Default)]
struct Tally {
    applied: usize,
    declined: usize,
}

/// What was decided across the whole program — the shape that says where to
/// look next without printing anything per site.
///
/// The two tiers are reported apart. Every pass files a `Subject::PassEffect` verdict
/// saying whether it changed anything, so those rows are as numerous as the
/// schedule and would bury the per-site verdicts they are not comparable to:
/// "this pass ran and moved nothing" is a coarse locator, "this index was not
/// proven non-negative" is an answer. Folding both into one ranked list reads
/// as though a pass declining to exist were the same kind of event as a proof
/// failing.
fn summary(log: &[Decision], budget: &Budget) -> Envelope {
    let mut sites: HashMap<(&str, Subject), Tally> = HashMap::new();
    let mut touched: Vec<&str> = Vec::new();
    let mut inert: Vec<&str> = Vec::new();
    for d in log {
        if d.subject == Subject::PassEffect {
            if d.outcome.applied() {
                touched.push(d.pass);
            } else {
                inert.push(d.pass);
            }
            continue;
        }
        let tally = sites.entry((d.pass, d.subject)).or_default();
        if d.outcome.applied() {
            tally.applied += 1;
        } else {
            tally.declined += 1;
        }
    }

    // Most-refused first: a reader opening a summary is looking for where the
    // proofs are failing, not for an alphabet.
    let mut rows: Vec<_> = sites.into_iter().collect();
    rows.sort_by(
        |((pass_a, subject_a), tally_a), ((pass_b, subject_b), tally_b)| {
            tally_b
                .declined
                .cmp(&tally_a.declined)
                .then(pass_a.cmp(pass_b))
                .then(subject_a.label().cmp(subject_b.label()))
        },
    );

    let declined: usize = rows.iter().map(|(_, tally)| tally.declined).sum();
    let by_subject: Vec<_> = rows
        .iter()
        .take(budget.grep_max)
        .map(|((pass, subject), tally)| {
            json!({ "pass": pass, "subject": subject.label(), "applied": tally.applied, "declined": tally.declined })
        })
        .collect();

    Envelope::pass(format!(
        "{} per-site decision(s), {declined} declined, across {} pass(es) that \
         changed something and {} that ran without changing anything",
        rows.iter()
            .map(|(_, tally)| tally.applied + tally.declined)
            .sum::<usize>(),
        touched.len(),
        inert.len()
    ))
    .with_data(json!({
        "by_subject": by_subject,
        "passes_that_changed_something": touched,
        "passes_that_changed_nothing": inert,
    }))
    .truncated(rows.len() > budget.grep_max)
}

/// Every refusal, optionally narrowed to one subject — the mode that did not
/// exist before the journal.
fn declined(unit: &Unit, log: &[Decision], subject: &str, budget: &Budget) -> Envelope {
    let want = subject.trim();
    // A pass that ran and changed nothing files a `PassEffect` refusal; it is
    // not a site's missing premise, and folding it in would put `NothingToDo`
    // at the top of the blocker histogram — the fold `summary` spends a
    // paragraph refusing.
    let mut hits: Vec<&Decision> = log
        .iter()
        .filter(|d| !d.outcome.applied())
        .filter(|d| d.subject != Subject::PassEffect)
        .filter(|d| want.is_empty() || want == "*" || d.subject.label().contains(want))
        .collect();
    // The budget cuts the list: refusals a reader can act on go first.
    hits.sort_by_key(|d| !d.outcome.names_missing_premise());
    if hits.is_empty() {
        return Envelope::new(
            Verdict::Empty,
            format!("nothing was declined for subject `{want}`"),
        );
    }
    let shown: Vec<_> = hits
        .iter()
        .take(budget.grep_max)
        .map(|d| decision_json(unit, d))
        .collect();
    Envelope::pass(format!(
        "{} refusal(s) for `{want}` over {} site(s)",
        hits.len(),
        distinct_sites(&hits)
    ))
    .with_data(json!({
        "declined": shown,
        "by_blocker": by_blocker(&hits),
        "total": hits.len(),
        "distinct_sites": distinct_sites(&hits),
    }))
    .truncated(hits.len() > budget.grep_max)
}

/// Where one refusal stands, for the purpose of counting places.
///
/// The smallest thing the verdict locates, and never a mixture: a per-access
/// verdict names its node, a whole-function conclusion names its function. Both
/// answer "how many places would have to be worked on", which is the question
/// the count is read for.
#[derive(PartialEq, Eq, Hash)]
enum Site {
    Node(HirNodeId),
    Function(FunctionId),
}

/// How many distinct places the refusals stand on.
///
/// A refusal is filed per pass *per obligation*, and several passes pose the
/// same obligation about the same access — so the refusal count is an upper
/// bound on the number of places to work on, not a count of them. Reading one
/// as the other overstates the work by the number of passes that looked, which
/// is the mistake this number exists to prevent.
///
/// A verdict that names no node is placed by its function instead. Dropping it
/// was the instrument's own defect and it read as the program's: a pass whose
/// conclusion is whole-function — "no local in this function carries a known
/// element count" — filed its refusals under no place at all, which reads as
/// unlocatable when what is missing is only the finer locator. A
/// decision carrying neither is genuinely unplaceable and still counts for
/// nothing.
fn distinct_sites(hits: &[&Decision]) -> usize {
    hits.iter()
        .filter_map(|d| match (d.node, d.function) {
            (Some(node), _) => Some(Site::Node(node)),
            (None, Some(f)) => Some(Site::Function(f)),
            (None, None) => None,
        })
        .collect::<HashSet<_>>()
        .len()
}

/// The refusals grouped by the premise that was missing, over **every** hit.
///
/// The list beside it is capped by the budget, so counting blockers off what
/// was printed reports the cap's shape rather than the program's — and the
/// first question asked of a large refusal set is which premise dominates it,
/// which decides where the work goes. The tally is a fold over the same
/// filtered set, so the two cannot disagree about what they cover.
fn by_blocker(hits: &[&Decision]) -> Vec<serde_json::Value> {
    let mut tally: HashMap<Blocker, Vec<&Decision>> = HashMap::new();
    for d in hits {
        if let Outcome::Declined(blocker) = d.outcome {
            tally.entry(blocker).or_default().push(d);
        }
    }
    // The name is rendered once per blocker, not once per comparison: it is
    // both the sort key and the printed field, and building it inside the
    // comparator would allocate two strings per compared pair.
    let mut rows: Vec<(String, Blocker, Vec<&Decision>)> = tally
        .into_iter()
        .map(|(blocker, sites)| (format!("{blocker:?}"), blocker, sites))
        .collect();
    // Most-refused first, then by name so equal counts print in a stable order
    // — a histogram read twice must not reshuffle.
    rows.sort_by(|a, b| b.2.len().cmp(&a.2.len()).then_with(|| a.0.cmp(&b.0)));
    rows.into_iter()
        .map(|(name, blocker, refusals)| {
            json!({
                "blocker": name,
                "count": refusals.len(),
                "sites": distinct_sites(&refusals),
                "unblocked_by": blocker.what_would_unblock(),
            })
        })
        .collect()
}

/// Every decision taken inside one function, by node.
fn one_function(unit: &Unit, log: &[Decision], name: &str, budget: &Budget) -> Envelope {
    let Some(f) = unit.hir.functions.iter().find(|f| f.name == name) else {
        return Envelope::new(Verdict::Empty, format!("no function `{name}`"));
    };
    // Two ways in, because a verdict is scoped two ways: a per-site verdict
    // names its node, which the body's node set places. A whole-function
    // verdict — inlining is the one that matters — has no site and names the
    // function, so matching only on nodes drops it and answers nothing.
    let nodes = body_nodes(f);
    let fid = f.id;
    let hits: Vec<&Decision> = log
        .iter()
        .filter(|d| d.node.is_some_and(|n| nodes.contains(&n)) || d.function == Some(fid))
        .collect();
    if hits.is_empty() {
        return Envelope::new(
            Verdict::Empty,
            format!("no decision recorded inside `{name}`"),
        );
    }
    let shown: Vec<_> = hits
        .iter()
        .take(budget.grep_max)
        .map(|d| decision_json(unit, d))
        .collect();
    let refused = hits.iter().filter(|d| !d.outcome.applied()).count();
    Envelope::pass(format!(
        "{} decision(s) in `{name}`, {refused} declined",
        hits.len()
    ))
    .with_data(json!({ "decisions": shown, "total": hits.len() }))
    .truncated(hits.len() > budget.grep_max)
}

/// From an emitted SSA name back to the node that produced it, and from there
/// to what was decided about it — the chain that had no link at all.
fn from_ir(unit: &Unit, log: &[Decision], value: &str) -> Envelope {
    let wanted = value.trim().trim_start_matches('%');
    let attribution = match compile_recording_attribution(unit) {
        Ok(attribution) => attribution,
        Err(AttributionRefusal::RecorderBusy) => {
            return Envelope::new(
                Verdict::Blocked,
                "a lowering attribution recorder is already live on this thread".to_string(),
            )
        }
        Err(AttributionRefusal::CodegenFailed) => {
            return Envelope::new(
                Verdict::Fail,
                "codegen failed, so no lowering could be attributed".to_string(),
            )
            .with_error(ErrorInfo::domain(
                "E_CODEGEN",
                "codegen failed while attributing".to_string(),
            ))
        }
    };
    let Some(node) = node_for_value(&attribution, wanted) else {
        return Envelope::new(
            Verdict::Empty,
            format!("`%{wanted}` was not attributed to any HIR node"),
        );
    };
    let site = attribution.iter().find(|l| l.node == node);
    let decisions: Vec<_> = log
        .iter()
        .filter(|d| d.node.map(|n| n.0) == Some(node))
        .map(|d| decision_json(unit, d))
        .collect();
    Envelope::pass(format!("`%{wanted}` comes from HIR node {node}")).with_data(json!({
        "node": node,
        "span_start": site.map(|l| l.span_start),
        "block": site.map(|l| l.block.clone()),
        "emitted": site.map(|l| l.values.clone()),
        "decisions": decisions,
    }))
}

/// Why no lowering could be attributed: the two causes call for different
/// next steps, so they are not one answer.
#[derive(Debug, PartialEq, Eq)]
enum AttributionRefusal {
    /// Another recorder owns the thread's log; retrying later can succeed.
    RecorderBusy,
    /// The program does not lower, so there is nothing to attribute.
    CodegenFailed,
}

/// Compile to IR with the attribution recorder live, and return what it saw.
/// The compiler is the unit's own, so a `target_cpu` / `target_features` the
/// request named shapes the lowering that is attributed.
fn compile_recording_attribution(unit: &Unit) -> Result<Vec<Lowering>, AttributionRefusal> {
    let live = attribution::recorder().ok_or(AttributionRefusal::RecorderBusy)?;
    let built = unit
        .compiler("why", OptLevel::O0)
        .compile_hir_to_ir_str(&unit.hir);
    let log = live.take();
    built
        .map(|_| log)
        .map_err(|_| AttributionRefusal::CodegenFailed)
}

/// Every `HirNodeId` inside a function body — the scope of a `fn:` answer.
fn body_nodes(f: &axle_hir::program::HirFunction) -> HashSet<axle_hir_core::ids::HirNodeId> {
    use axle_hir::visitor::{walk_hir_expr, HirVisit};

    struct Ids {
        ids: HashSet<axle_hir_core::ids::HirNodeId>,
    }
    impl HirVisit for Ids {
        fn visit_expr(&mut self, e: &axle_hir::expr::HirExpr) {
            self.ids.insert(e.id);
            walk_hir_expr(self, e);
        }
    }
    let mut ids = Ids {
        ids: HashSet::new(),
    };
    ids.visit_block(&f.body);
    ids.ids
}

#[cfg(test)]
mod tests {
    use crate::compile;

    use super::*;

    const TINY: &str = "fn main() : void {}";

    /// A busy recorder is its own answer, not a codegen failure.
    #[test]
    fn test_from_ir_names_a_busy_recorder_apart_from_a_codegen_failure() {
        let unit = compile::compile_once(TINY, "<test>.axle")
            .unwrap_or_else(|_| panic!("a trivial program compiles"));
        let held = attribution::recorder().expect("nothing else records on this thread");
        let refusal = compile_recording_attribution(&unit).expect_err("the log is owned");
        drop(held);
        assert_eq!(refusal, AttributionRefusal::RecorderBusy);
    }
}
