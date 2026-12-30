//! Each function's conditional return summary: what it returns, and the premise
//! that makes the answer true.
//!
//! # Why conditional
//!
//! An unconditional interval says nothing about the shape this exists for. A mixer
//! `s = (s * 48271) % M` returns a value in `[0, M-1]` when its seed is in
//! `[0, M-1]`, and ⊤ otherwise: without an upper bound the product overflows, and
//! without a lower one the signed `%` takes the dividend's sign. So the premise
//! travels with the result — the callee assumes it, `range` checks it at each call
//! site against the intervals that site proved.
//!
//! # What it unblocks
//!
//! A **cycle**: `s = mix(s, …)` in a caller's loop feeds the argument from the
//! callee's own return, so a `Call` read as ⊤ leaves the caller's local unbounded
//! from the second iteration, the join over the callee's call sites is never
//! complete, and its parameter is seeded at no number of tours. Raising the tour cap
//! does not help; only a fact about the return does.
//!
//! # Where the premise comes from
//!
//! The body's own **modulus** ladder — the `|C| - 1` rungs `range` already collects
//! for loop widening. `[0, +inf)` is enough for a straight-line mixer but not for
//! one wrapping the recurrence in a loop: the loop-head join takes the entry value,
//! so the body returns `[0, +inf)` and there is nothing to narrow against. Assuming
//! `[0, C-1]` keeps the join there and lets the body reproduce it; `[0, +inf)`
//! remains the last candidate, for a body with no modulus.
//!
//! # Methods
//!
//! A summary is keyed by the [`FunctionId`] that runs, so a class method is
//! summarised by the same loop as a free function and read through the
//! `(class, method)` slot a `Method` call names. That is sound because dispatch
//! on a class is static: one slot is one body, whatever the receiver's runtime
//! class, so no override can run in its place. A `TraitMethod` or `Indirect`
//! callee selects its body at run time and reads as ⊤. The receiver is no
//! integer parameter — a field it holds reads ⊤ in the body — so it takes part
//! in neither the premise nor the summary's derivation.
//!
//! # An unconditional summary beats a conditional one
//!
//! When the body proves a result with **no** assumption about its arguments, and
//! that result lies inside what the conditional ladder proved, the summary is
//! published with premise ⊤: a `wrap` folding any integer into `[0, C-1]` must
//! answer for the negative argument a caller holds, which a `[0, +inf)` premise
//! would refuse.
//!
//! # Soundness
//!
//! Nothing is published until the premise is **reproduced** (`result <= premise`):
//! interpreted under `P` the body returns inside `P`, so a caller proving its
//! arguments in `P` gets a result in `P`. Recursion needs no special case — a call
//! to a function with no summary yet reads ⊤, so a cycle's return join contains ⊤
//! and is never published. Every published interval is thus derived from ⊤ or an
//! already-sound one, making the chain sound by induction; stopping early loses
//! precision only.
//!
//! That rests entirely on the join covering **every** return, so the set comes from
//! [`axle_hir::query::return_sites`], the one place that knows a function returns
//! through two carriers — an explicit `return e;` **and** the body's lifted tail
//! expression. Joining over the first alone is not a weaker summary but a false one:
//! `if (x < 0) { return 0; }` followed by a tail `x + 3` publishes `[0, 0]`, and a
//! caller indexing with that result drops a bounds check on an out-of-bounds access.
//!
//! Run from [`crate::hir_analyses::nonneg_params::run`]'s tour loop — the fixpoint
//! the parameter seeds and these summaries share, either unlocking the other on the
//! next tour.

use std::collections::HashMap;

use axle_hir_core::ids::{FunctionId, HirNodeId, ParamId};
use axle_interval::Interval;

use axle_hir::program::{HirFunction, HirProgram, HirReturnBound};
use axle_hir::query::return_sites;

use axle_sema_facts::int::ty_range::int_type_range;
use axle_sema_kernel::dataflow::last_inputs::LastInputs;

use crate::hir_analyses::range::{self, CalleeSummaries};

use super::callee_lists::CalleeLists;

/// The summaries of one program, derived incrementally across the tours of the
/// seeding fixpoint.
///
/// A function's summary is a function of its body and of the summaries its body can
/// read ([`CalleeSummaries::read_by`]), and the interpretation runs on a clone that
/// [`interpret_under`] throws away. A tour that left those summaries as they were
/// would re-derive the same answer, so the derivation — a ladder of
/// interpretations of a body clone — is skipped instead of repeated.
///
/// Staleness would cost precision and never soundness: every published summary is
/// a true premise-to-result claim on its own, and a looser one is not a false one.
pub(in crate::hir_analyses) struct ReturnSummaries {
    summarisable: Vec<FunctionId>,
    /// What each function was last derived from.
    derived_from: LastInputs<FunctionId, CalleeSummaries>,
}

impl ReturnSummaries {
    /// The summarisable functions of `program`, none derived yet.
    pub(in crate::hir_analyses) fn of(program: &HirProgram) -> Self {
        Self {
            summarisable: program
                .functions
                .iter()
                .filter(|f| is_summarisable(f))
                .map(|f| f.id)
                .collect(),
            derived_from: LastInputs::default(),
        }
    }

    /// Derive and publish the summary of every function whose callees' summaries
    /// moved since its last derivation — free functions and class methods alike,
    /// the summary being keyed by the function that runs. `known` is the tour's
    /// snapshot of what the program carries; `callees` lists what each body names.
    pub(in crate::hir_analyses) fn publish(
        &mut self,
        program: &mut HirProgram,
        callees: &CalleeLists,
        known: &CalleeSummaries,
    ) {
        let mut published: HashMap<FunctionId, HirReturnBound> = HashMap::new();

        for &id in &self.summarisable {
            let Some(function) = program.try_function(id) else {
                continue;
            };
            let Some(under) = self.derived_from.moved(id, known.read_by(id, callees)) else {
                continue;
            };

            // The shared enumeration, never a local walk: both return carriers are
            // listed there, and a summary derived from a subset of them is a claim
            // the omitted path breaks.
            let ret_nodes = return_sites::return_value_nodes(function);
            if ret_nodes.is_empty() {
                continue;
            }
            if let Some(bound) = derive_return_bound(function, &ret_nodes, under) {
                published.insert(id, bound);
            }
        }

        program.fn_return_bounds.extend(published);
    }
}

/// Find the weakest premise the body reproduces a result under, or give up.
///
/// The conditional ladder ([`conditional_bound`]) comes first and the unconditional
/// probe second: when the body proves a result no looser than the ladder's with
/// **no** assumption about its arguments, that summary replaces the ladder's, because
/// a call site then never has to establish a premise. A `wrap` that folds any
/// integer into `[0, C-1]` is the shape — assuming `[0, +inf)` would refuse exactly
/// the negative argument it exists to fold, so a caller holding an unbounded `v`
/// would read ⊤. The upgrade is **only** taken when the unconditional result is
/// contained in the conditional one: a mixer `(s * a) % M` is `[0, M-1]` for a
/// non-negative seed and `[-(M-1), M-1]` for any, and replacing the first by the
/// second would lose the sign the caller's loop carries across its back edge.
fn derive_return_bound(
    f: &HirFunction,
    ret_nodes: &[HirNodeId],
    known: &CalleeSummaries,
) -> Option<HirReturnBound> {
    let conditional = conditional_bound(f, ret_nodes, known);
    let unconditional = interpret_under(f, Interval::top(), ret_nodes, known)
        .filter(|result| says_more_than_the_type(f, *result))
        .map(|result| HirReturnBound {
            premise: Interval::top(),
            result,
        });
    match (conditional, unconditional) {
        (Some(c), Some(u)) if !u.result.le(c.result) => Some(c),
        (conditional, unconditional) => unconditional.or(conditional),
    }
}

/// Whether `result` bounds the value tighter than the return type already does.
/// A result that is the whole window of the type (a field read, truncated)
/// proves nothing a caller does not know.
fn says_more_than_the_type(f: &HirFunction, result: Interval) -> bool {
    !result.is_empty()
        && result != Interval::top()
        && Some(result) != int_type_range(&f.return_type)
}

/// Find a premise the body reproduces, or give up.
///
/// **The candidates come from the body's own moduli.** A `x % C` says the value it
/// produces has magnitude below `|C|`, and `range` already turns that into a
/// widening threshold so a loop fixpoint stops at `|C| - 1` instead of ⊤. The same
/// ladder is the right source of premises: the modulus a body confines itself by is
/// the one interval worth assuming about its input, and it is read off the body
/// rather than guessed.
///
/// Why the ladder and not a plain `[0, +inf)`. That weaker premise works for a
/// straight-line mixer — narrowing its result once gives the modulus back — but not
/// for one wrapping the recurrence in a **loop**: the loop-head join takes the
/// entry value, `[0, +inf)` dominates the body's `[0, C-1]`, and the result comes
/// back `[0, +inf)`. There is then nothing to narrow against, so nothing is
/// published. Assuming `[0, C-1]` at the entry instead makes the join stay there,
/// and the body reproduces it. `[0, +inf)` is kept as the last candidate, for a
/// body with no modulus at all.
///
/// **Nothing is published until the premise is reproduced** (`result <= premise`).
/// That is the assume-guarantee step: interpreted under `P` the body returns inside
/// `P`, so a caller proving its arguments in `P` gets a result in `P` — and the
/// caller's own loop fixpoint can carry that across an iteration, which is what
/// `s = mix(s, …)` needs.
fn conditional_bound(
    f: &HirFunction,
    ret_nodes: &[HirNodeId],
    known: &CalleeSummaries,
) -> Option<HirReturnBound> {
    let mut candidates: Vec<Interval> = range::modulus_ceilings(&f.body)
        .into_iter()
        .take(MAX_PREMISE_CANDIDATES)
        .map(|hi| Interval::range(0, hi))
        .collect();
    candidates.push(Interval::range(0, axle_interval::POS_INF));

    for premise in candidates {
        let result = interpret_under(f, premise, ret_nodes, known)?;
        if result.le(premise) {
            return Some(HirReturnBound { premise, result });
        }
    }
    None
}

/// How many modulus candidates are tried, largest first.
///
/// Each one costs a full re-interpretation of the body, per derivation, so the ladder is
/// capped rather than walked whole. Three covers a body confining itself by more
/// than one modulus; past that the premise is being guessed rather than read.
const MAX_PREMISE_CANDIDATES: usize = 3;

/// The join of `f`'s return intervals when every integer parameter is assumed
/// inside `premise`, or `None` when a return went unrecorded.
///
/// Interpreted on a **clone**: the premise is an assumption, so the `Elided` stamps
/// and marks the interpretation produces must not reach the program. Only the joined
/// interval leaves, and it leaves paired with the premise that earned it.
fn interpret_under(
    f: &HirFunction,
    premise: Interval,
    ret_nodes: &[HirNodeId],
    known: &CalleeSummaries,
) -> Option<Interval> {
    let seeds: HashMap<ParamId, Interval> = f
        .params
        .iter()
        .filter(|p| p.ty.is_integer())
        .map(|p| (p.id, premise))
        .collect();
    let mut probe = f.clone();
    let marks = range::interpret_with_param_seeds(&mut probe, seeds, known).returns;

    // An unrecorded return is one the interpretation never reached, and a single
    // such path is enough to make the summary false — so nothing is published
    // rather than the join of the rest.
    let returned: Option<Vec<Interval>> = ret_nodes
        .iter()
        .map(|node| marks.get(node).copied())
        .collect();
    returned.map(Interval::join_all)
}

/// Whether a body may be interpreted for a return summary. Deliberately *not*
/// gated on [`EnumeratedCalls`]: the summary makes no claim about the callers, so
/// their visibility is irrelevant — the premise travels with each use.
fn is_summarisable(f: &HirFunction) -> bool {
    !f.is_native
        && !f.is_machine()
        && !f.carried_body
        && !f.is_template_body
        && f.type_params.is_empty()
        && f.return_type.is_integer()
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::expr::HirArithBinary;
    use axle_hir_core::ids::HirNodeId;
    use axle_hir_core::ops::ArithOp;
    use axle_hir_core::ty::HirType;
    use axle_hir_core::ty::ScalarSignedness;

    use axle_hir::expr::{HirCallExpr, HirCallTarget, HirExpr, HirExprKind};
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

    use super::*;

    /// The summaries `program` carries, over what it declares.
    fn known_of(program: &HirProgram) -> CalleeSummaries {
        CalleeSummaries::declared_windows_of(program).refreshed_from(program)
    }

    /// A fresh table over `program`, published once from the program as it is.
    fn publish_once(program: &mut HirProgram) {
        let callees = CalleeLists::of(program);
        let known = known_of(program);
        ReturnSummaries::of(program).publish(program, &callees, &known);
    }

    fn lit(id: u32, n: i128) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(id),
            Span::dummy(),
            HirType::I64,
            HirExprKind::IntLiteral(n),
        )
    }

    /// The node id of the summed expression fixtures return.
    const SUM_NODE: HirNodeId = HirNodeId::new(90);

    /// The addend the callee-result fixture sums onto `CALLEE_RESULT`.
    const ADDEND: i128 = 3;

    /// `lhs + rhs` at [`SUM_NODE`]: an arithmetic expression, not a literal, so
    /// the interpretation bounds it and no return form names it — a caller reads
    /// the bound only once the callee's summary is published.
    fn sum_of(lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        HirExpr::new(
            SUM_NODE,
            Span::dummy(),
            HirType::I64,
            HirExprKind::ArithBinary(HirArithBinary {
                div: Default::default(),
                op: ArithOp::Add,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                unified_ty: HirType::I64,
                exactness: Default::default(),
                signedness: ScalarSignedness::Signed,
            }),
        )
    }

    /// `fn f() : i64 { return <a>; <tail> }` — the two-carrier body.
    fn two_carrier_fn(early: HirExpr, tail: HirExpr) -> HirFunction {
        let mut body = HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Return(Some(early)),
                Span::dummy(),
            )],
            Span::dummy(),
        );
        body.result = Some(Box::new(tail));
        HirFunction {
            name: "f".into(),
            return_type: HirType::I64,
            effective_return_type: HirType::I64,
            body,
            ..Default::default()
        }
    }

    /// The summary must be derived from **both** carriers. Reading only the
    /// explicit `return 0;` here publishes `[0, 0]` for a function that also
    /// returns `9` — a bound its own tail path breaks, which is what let a
    /// caller drop a bounds check on an out-of-bounds index.
    #[test]
    fn test_publish_joins_the_tail_expression_with_the_explicit_return() {
        let mut p = HirProgram::new();
        p.push_function(two_carrier_fn(lit(1, 0), lit(2, 9)));
        publish_once(&mut p);
        let bound = p
            .fn_return_bounds
            .get(&p.functions[0].id)
            .copied()
            .expect("a body with two literal returns must summarise");
        assert!(
            !bound.result.le(Interval::range(0, 0)),
            "the summary must cover the tail return too, got {:?}",
            bound.result
        );
        assert!(
            Interval::range(9, 9).le(bound.result),
            "the tail value 9 must sit inside the published result, got {:?}",
            bound.result
        );
    }

    /// Error case (CONV-033): a body whose only return is unreachable by the
    /// interpretation publishes nothing rather than the join of the rest.
    #[test]
    fn test_publish_body_with_no_return_publishes_nothing() {
        let mut p = HirProgram::new();
        p.push_function(HirFunction {
            name: "f".into(),
            return_type: HirType::I64,
            effective_return_type: HirType::I64,
            body: HirBlock::new(Vec::new(), Span::dummy()),
            ..Default::default()
        });
        publish_once(&mut p);
        assert!(p.fn_return_bounds.is_empty());
    }

    const CALLEE_RESULT: i128 = 7;

    /// `fn <name>() : i64 { return <value>; }`.
    fn returning(name: &str, value: HirExpr) -> HirFunction {
        HirFunction {
            name: name.into(),
            return_type: HirType::I64,
            effective_return_type: HirType::I64,
            body: HirBlock::new(
                vec![HirStmt::new(
                    HirStmtKind::Return(Some(value)),
                    Span::dummy(),
                )],
                Span::dummy(),
            ),
            ..Default::default()
        }
    }

    fn call_of(callee: FunctionId, node: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(node),
            Span::dummy(),
            HirType::I64,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(callee),
                args: Vec::new(),
                callee_span: Span::dummy(),
                effect: Default::default(),
            }),
        )
    }

    /// A caller that precedes its callee in the function table: its summary exists
    /// only once the callee's has been published, which is a later `publish` on
    /// the same table. A table that skipped a function after its first derivation,
    /// or left the callee out of what it compares, would never publish it.
    #[test]
    fn test_publish_rederives_a_caller_once_its_callee_has_a_summary() {
        let mut p = HirProgram::new();
        let callee = FunctionId::new(1);
        let caller = p.push_function(returning("caller", call_of(callee, 1)));
        let callee_result = sum_of(lit(2, CALLEE_RESULT - ADDEND), lit(3, ADDEND));
        p.push_function(returning("callee", callee_result));
        let callees = CalleeLists::of(&p);
        let mut summaries = ReturnSummaries::of(&p);

        let known = known_of(&p);
        summaries.publish(&mut p, &callees, &known);
        assert!(
            !p.fn_return_bounds.contains_key(&caller),
            "the callee had no summary yet, so the caller reads it as unbounded"
        );
        assert!(p.fn_return_bounds.contains_key(&callee));

        let known = known_of(&p);
        summaries.publish(&mut p, &callees, &known);
        let bound = p
            .fn_return_bounds
            .get(&caller)
            .copied()
            .expect("the callee's summary moved, so the caller is derived again");
        assert!(bound
            .result
            .le(Interval::range(CALLEE_RESULT, CALLEE_RESULT)));
    }

    /// A function that calls nothing has the inputs it had: the emptied table stays
    /// empty, so the second `publish` derived nothing.
    #[test]
    fn test_publish_unchanged_inputs_derives_nothing_again() {
        let mut p = HirProgram::new();
        let leaf = p.push_function(returning("leaf", lit(1, CALLEE_RESULT)));
        let callees = CalleeLists::of(&p);
        let mut summaries = ReturnSummaries::of(&p);
        let declared = CalleeSummaries::declared_windows_of(&p);

        summaries.publish(&mut p, &callees, &declared);
        assert!(p.fn_return_bounds.contains_key(&leaf));
        let known = declared.refreshed_from(&p);
        p.fn_return_bounds.clear();
        summaries.publish(&mut p, &callees, &known);
        assert!(p.fn_return_bounds.is_empty());
    }

    /// What a body reads moves with the summary of a function it names, and with no
    /// other one.
    #[test]
    fn test_read_by_moves_with_the_named_callees_alone() {
        const CALLEE: FunctionId = FunctionId::new(1);
        const STRANGER: FunctionId = FunctionId::new(2);
        let mut p = HirProgram::new();
        let caller = p.push_function(returning("caller", call_of(CALLEE, 1)));
        p.push_function(returning("callee", lit(2, CALLEE_RESULT)));
        p.push_function(returning("stranger", lit(3, CALLEE_RESULT)));
        let callees = CalleeLists::of(&p);
        let declared = CalleeSummaries::declared_windows_of(&p);
        let bound = HirReturnBound {
            premise: Interval::top(),
            result: Interval::constant(CALLEE_RESULT),
        };
        let read_by_caller = |p: &HirProgram| declared.refreshed_from(p).read_by(caller, &callees);

        let before = read_by_caller(&p);
        p.fn_return_bounds.insert(STRANGER, bound);
        assert!(read_by_caller(&p) == before);
        p.fn_return_bounds.insert(CALLEE, bound);
        assert!(read_by_caller(&p) != before);
    }
}
