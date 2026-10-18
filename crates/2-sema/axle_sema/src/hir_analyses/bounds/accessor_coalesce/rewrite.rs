//! The rewrite walk: a `recv.get(i) ?? d` over a recognised bounded read becomes
//! `!<guard> ? <element> : d`.
//!
//! **Entry**: the accessors of `shape.rs` and a body no later stamp has read.
//! **Exit**: each qualifying `??` is a `Ternary` whose condition and then-arm are
//! fresh clones of the callee's guard and happy path, and whose else-arm is the
//! original default, moved rather than copied.
//!
//! # What it tells the journal
//!
//! Every `??` this walk *considers* files one verdict: the opening, or the
//! premise that kept it closed — a non-call operand, a callee that resolves to no
//! body or is not a bounded read, a call with no receiver, a non-scalar result, an
//! arity or index mismatch, an operand not safe to evaluate twice, or a guard of
//! the wrong shape. The verdict is filed where `Rewrite::opened` concludes, so
//! the refusals the walk used to collapse into one silent `None` are told apart.

use std::collections::{HashMap, HashSet};
use std::mem;

use axle_hir::decision::{record, Blocker, Decision, Outcome, Subject};
use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};
use axle_hir::{
    FunctionId, HirConditional, HirExpr, HirExprKind, HirNodeId, HirProgram, LocalId,
    NodeIdAllocator, Reason,
};

use super::shape::{BoundedReadAccessor, IndexLowerBound, OpenedRead};
use crate::hir_analyses::nonneg_facts::{interval_proves_nonneg, SRC_RANGE};
use crate::hir_analyses::relational::methods::MethodTable;
use crate::hir_analyses::relational::nonneg_locals;

/// Entry point: rewrite every qualifying `recv.get(i) ?? d` in `program`.
pub(crate) fn run(program: &mut HirProgram) {
    let reads = BoundedReadAccessor::all(program);
    if reads.is_empty() {
        return;
    }
    let table = MethodTable::build(program);
    let proved_nonneg = proved_nonneg_nodes(program);
    let mut ids = program.take_node_id_allocator();
    for function in program.iter_rewritable_functions_mut() {
        // The lower-bound witness `fault_lower` discharges its own reads on: the
        // relational set (a loop counter's `i = i + 1` self-induction, which no
        // interval domain reaches) unioned with `index_signedness`'s stamped seed.
        let mut nonneg = function.nonneg_locals.clone();
        nonneg.extend(nonneg_locals(&function.body));
        let mut walk = Rewrite {
            reads: &reads,
            table: &table,
            proved_nonneg: &proved_nonneg,
            nonneg: &nonneg,
            ids: &mut ids,
        };
        walk.visit_block(&mut function.body);
    }
    program.restore_node_id_allocator(ids);
}

/// The nodes `range` proved `>= 0`, as a set the walk can read while the program's
/// functions are borrowed mutably.
///
/// The table is keyed by the node a call carried before it was opened, and the
/// opening re-mints the clone's ids, so the answer has to be taken from the
/// original actual.
fn proved_nonneg_nodes(program: &HirProgram) -> HashSet<HirNodeId> {
    program
        .nonneg_values
        .iter()
        .filter(|(id, interval)| {
            id.is_table_keyable() && interval_proves_nonneg(**interval, SRC_RANGE)
        })
        .map(|(id, _)| *id)
        .collect()
}

struct Rewrite<'a> {
    reads: &'a HashMap<FunctionId, BoundedReadAccessor>,
    table: &'a MethodTable,
    proved_nonneg: &'a HashSet<HirNodeId>,
    nonneg: &'a HashSet<LocalId>,
    ids: &'a mut NodeIdAllocator,
}

impl HirVisitMut for Rewrite<'_> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        // Operands first: a default holding another such `??` is rewritten
        // before it is moved into the else-arm.
        walk_hir_expr_mut(self, expr);
        let Some(opened) = self.opened(expr) else {
            return;
        };
        expr.kind = match mem::replace(&mut expr.kind, HirExprKind::Error) {
            HirExprKind::NullCoalesce(coalesce) => HirExprKind::Ternary(HirConditional {
                cond: Box::new(opened.in_range),
                then_expr: Box::new(opened.element),
                else_expr: coalesce.rhs,
            }),
            unchanged => unchanged,
        };
    }
}

impl Rewrite<'_> {
    /// The opened check for `expr`, when it is a `??` over a call this pass may
    /// open up; `None` leaves the node as it is.
    ///
    /// The receiver and each actual are evaluated in the guard and again in the
    /// happy path, so each must be repeatable. The result of the `??` must itself
    /// be a plain scalar: the then-arm is the bare element, with no nullable slot
    /// to lift it into.
    ///
    /// From the point the expression is known to be a `??`, every exit files a
    /// verdict through `file` / `refuse` — a `??` the walk looked at and
    /// concluded about is a site, whether it opened or not. A non-`??` expression
    /// is not a site and files nothing.
    fn opened(&mut self, expr: &HirExpr) -> Option<OpenedRead> {
        let HirExprKind::NullCoalesce(coalesce) = &expr.kind else {
            return None;
        };
        let node = expr.id;
        let HirExprKind::Call(call) = &coalesce.lhs.kind else {
            return refuse(
                node,
                Blocker::CoalesceOperandNotACall,
                "the `??` operand is not a call",
            );
        };
        let Some(fid) = self.table.callee(call) else {
            return refuse(node, Blocker::OpenWorld, "the callee resolves to no body");
        };
        let Some(read) = self.reads.get(&fid) else {
            return refuse(
                node,
                Blocker::CalleeIsNotABoundedRead,
                "the callee is not a recognised bounded-read accessor",
            );
        };
        let Some((receiver, actuals)) = call.args.split_first() else {
            return refuse(
                node,
                Blocker::AccessorCallHasNoReceiver,
                "the accessor call carries no receiver actual",
            );
        };
        if !expr.ty.is_value_primitive() {
            return refuse(
                node,
                Blocker::ElementTypeNotScalar,
                "the `??` result is not an ownership-free scalar",
            );
        }
        if call.args.len() != read.arity() {
            return refuse(
                node,
                Blocker::MethodShapeNotCallable,
                "the call's arity disagrees with the accessor's",
            );
        }
        let repeatable =
            receiver.is_binding_place() && actuals.iter().all(HirExpr::is_repeatable_operand);
        if !repeatable {
            return refuse(
                node,
                Blocker::ArgumentNotDuplicable,
                "the receiver or an actual is not safe to evaluate a second time",
            );
        }
        let Some(index) = call.args.get(read.index_param()) else {
            return refuse(
                node,
                Blocker::MethodShapeNotCallable,
                "the call carries no actual at the accessor's index position",
            );
        };
        let Some(opened) = read.open(&call.args, self.lower_bound(index), expr.span, self.ids)
        else {
            return refuse(
                node,
                Blocker::AccessorGuardNotTheExpectedShape,
                "the accessor's fault guard is not the shape the opening splices",
            );
        };
        file(
            node,
            Outcome::Applied(Reason::AccessorReadOpened),
            "the `??` opened into the accessor's own guard",
        );
        Some(opened)
    }

    fn lower_bound(&self, index: &HirExpr) -> IndexLowerBound {
        let proved = self.proved_nonneg.contains(&index.id)
            || index_local(index).is_some_and(|local| self.nonneg.contains(&local));
        if proved {
            IndexLowerBound::ProvedNonNegative
        } else {
            IndexLowerBound::Unproved
        }
    }
}

/// The local an index actual names directly, if any.
///
/// A cast or an arithmetic index names none: the node-level witness covers
/// those, and peeling a cast here could drop a *narrowing* that turns a
/// non-negative operand negative — the lower half would then be dropped on a
/// value the guard must still catch.
fn index_local(index: &HirExpr) -> Option<LocalId> {
    match &index.kind {
        HirExprKind::Local(id) => Some(*id),
        _ => None,
    }
}

/// File one `??` site's verdict, if this thread is recording.
fn file(node: HirNodeId, outcome: Outcome, detail: &'static str) {
    record(move || Decision {
        pass: "accessor_coalesce",
        function: None,
        node: Some(node),
        subject: Subject::FaultDisposition,
        outcome,
        detail: detail.to_string(),
    });
}

/// File one refused `??` site and answer `None`, so every early return from the
/// recogniser transcribes the premise it lacked.
fn refuse(node: HirNodeId, blocker: Blocker, detail: &'static str) -> Option<OpenedRead> {
    file(node, Outcome::Declined(blocker), detail);
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One `??` the pass opens (the `ArrayList.get` bounded read) beside one it
    /// refuses (a `??` over a nullable parameter, whose operand is a bare local).
    /// Both are sites it considered, so both must file — the refusal the walk
    /// used to collapse into a bare `None` is the whole point.
    const FIXTURE: &str = "use std::collections::ArrayList;\n\
                           @inline(never)\n\
                           fn probe(h : ArrayList<i64>, k : i32) : i64 { return h.get(k) ?? 7; }\n\
                           fn f(q : i32 | null) : i32 { return q ?? 0; }\n";

    fn verdicts() -> Vec<Decision> {
        let recorder = axle_hir::decision::recorder().expect("a fresh thread is not recording");
        let _hir = crate::tests::analyze_code_uninlined(FIXTURE);
        recorder.take()
    }

    /// The bounded read opens, and the verdict names that opening rather than a
    /// proof the pass does not make.
    #[test]
    fn test_run_files_the_opening_of_a_bounded_read_coalesce() {
        let log = verdicts();
        assert!(
            log.iter().any(|d| d.pass == "accessor_coalesce"
                && d.outcome == Outcome::Applied(Reason::AccessorReadOpened)),
            "the bounded-read `??` files its opening: {log:?}"
        );
    }

    /// The `??` over a non-call operand is a site the walk considered and
    /// refused, so it must file its premise rather than stay silent.
    #[test]
    fn test_run_files_the_refusal_of_a_non_call_coalesce_operand() {
        let log = verdicts();
        assert!(
            log.iter().any(|d| d.pass == "accessor_coalesce"
                && d.outcome == Outcome::Declined(Blocker::CoalesceOperandNotACall)),
            "the `??` over a local files its refusal: {log:?}"
        );
    }
}
