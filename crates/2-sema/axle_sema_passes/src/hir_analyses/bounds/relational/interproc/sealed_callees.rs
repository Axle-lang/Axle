//! The one answer to "may an entry fact for this function be concluded from the call
//! sites this analysis found?".
//!
//! Entry: the program, the method-resolution table and the set of bodies whose calls
//! the consumer actually records. Exit: [`SealedCallees::permits`], `true` only when
//! every call that can reach a function is one of those records.
//!
//! An entry fact (`n <= h.size()` at a callee's entry) is worth the completeness of
//! the call-site list it is discharged over. Two things make a list incomplete, and
//! both are asked here rather than per consumer:
//!
//! - **The callee escapes enumeration** — a function value, an override, a trait slot,
//!   an exported symbol. [`EnumeratedCalls`] owns that question and is delegated to;
//!   the C-export flag is checked here beside it.
//! - **A caller was never recorded** — its body is not one the consumer solves (a
//!   control-flow shape the builder refuses, an async frame, a carried generic body) or
//!   it is a lambda. Its calls are absent from the list, so "every recorded site proves
//!   it" would be true of a strict subset of the callers.
//!
//! # Which way it errs
//!
//! Towards `false`: a function that is not sealed receives no entry fact, which costs
//! the elision it would have enabled and never removes a guard. A program that is not
//! first-order (an indirect or trait-dispatched call anywhere, a lambda body included)
//! seals nothing, so the interprocedural tier stands down as one piece rather than
//! function by function.
//!
//! # What it tells the journal
//!
//! Every function the gate considers files one verdict under the relational pass
//! name — sealed, or the premise that unsealed it (`c_export`, an unenumerable
//! call site, an unrecorded caller). A program that is not first-order files a
//! single program-wide refusal instead, since the shared premise is not any one
//! callee's. The verdicts are filed for the callers a solve records, so the same
//! function may carry one verdict per consumer: each states the premise in its
//! own `detail`.
//!
//! This gate answers the **entry-fact** question alone. The class-positivity
//! discharge and the grow-precondition tier carry their own completeness gates —
//! enumeration plus the double-underscore privacy contract — and do not consult
//! this module, so their refusals are not filed here and a quiet journal is not
//! evidence they fired.

use std::collections::HashSet;

use axle_hir::expr::{HirCallTarget, HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::visitor::{walk_hir_expr, HirVisit};
use axle_hir::visitor::{walk_hir_function, walk_hir_lambda};
use axle_hir_core::ids::FunctionId;
use axle_hir_core::stamp::Reason;

use axle_sema_decisions::{record, Blocker, Decision, Outcome, Subject};

use crate::hir_analyses::enumerated_calls::EnumeratedCalls;
use crate::hir_analyses::relational::methods::MethodTable;
use crate::hir_analyses::relational::PASS_NAME;

/// Which caller bodies a consumer's call-site list covers.
#[derive(Clone, Copy)]
pub(crate) enum RecordedCallers<'a> {
    /// Every non-native body is scanned for its direct calls; a caller whose dataflow
    /// harvest is missing contributes an empty relation, which the consumer's meet
    /// turns into "nothing holds".
    EveryBody,
    /// Only these functions' calls are in the list; any other body that calls a
    /// function takes that function out of the sealed set.
    Only(&'a HashSet<FunctionId>),
}

/// The functions whose entry facts may be concluded from recorded call sites.
pub(crate) struct SealedCallees {
    first_order: bool,
    sealed: HashSet<FunctionId>,
}

impl SealedCallees {
    /// Classify every function of `program` against the callers `recorded` names.
    pub(crate) fn build(
        program: &HirProgram,
        table: &MethodTable,
        recorded: RecordedCallers<'_>,
    ) -> Self {
        let first_order = is_first_order(program);
        if !first_order {
            // The tier stands down as one piece, so the premise is program-wide
            // and filed once: repeating it per function would bury the per-callee
            // refusals it is not comparable to.
            record(|| Decision {
                pass: PASS_NAME,
                function: None,
                node: None,
                subject: Subject::BoundsCheck,
                outcome: Outcome::Declined(Blocker::OpenWorld),
                detail: "the program is not first-order — an indirect or trait-dispatched \
                         call, or no `main` — so no call-site list is complete"
                    .to_string(),
            });
            return Self {
                first_order,
                sealed: HashSet::new(),
            };
        }
        let enumerated = EnumeratedCalls::build(program);
        let unrecorded = callees_of_unrecorded_bodies(program, table, recorded);
        // The gate answers the same question over two caller sets — every body,
        // and only the units a solve records — and the two can disagree on a
        // callee called from a body only one of them sees. The scope keeps the
        // two verdicts from reading as a contradiction.
        let scope = match recorded {
            RecordedCallers::EveryBody => "every body recorded",
            RecordedCallers::Only(_) => "only the recorded units counted",
        };
        let mut sealed = HashSet::new();
        for f in program.iter_user_functions() {
            // A program entry or a template body is emitted by no caller, so a
            // sealing verdict about it answers a question nobody asks.
            if f.is_program_entry() || f.is_template_body {
                continue;
            }
            let (outcome, detail) = verdict(f, &enumerated, &unrecorded);
            if outcome.applied() {
                sealed.insert(f.id);
            }
            file(f.id, outcome, detail, scope);
        }
        Self {
            first_order,
            sealed,
        }
    }

    /// `true` when every call into `id` is one the consumer records.
    pub(crate) fn permits(&self, id: FunctionId) -> bool {
        self.sealed.contains(&id)
    }

    /// `false` when an indirect or trait-dispatched call exists anywhere, or there is
    /// no `main`: nothing is sealed and a whole-program tier has nothing to rest on.
    pub(crate) fn is_first_order(&self) -> bool {
        self.first_order
    }
}

/// One function's sealing verdict, and the reason a reader sees. The three
/// refusals name the premise that unseals the callee — in the gate's own order,
/// so the first that fails is the one reported.
fn verdict(
    f: &HirFunction,
    enumerated: &EnumeratedCalls,
    unrecorded: &HashSet<FunctionId>,
) -> (Outcome, &'static str) {
    if f.c_export {
        (
            Outcome::Declined(Blocker::CalleeIsExported),
            "the function is a C-exported symbol, callable from outside this compilation",
        )
    } else if !enumerated.complete(f.id) {
        (
            Outcome::Declined(Blocker::CalleeEscapesEnumeration),
            "a call into the function can come from a site the walk cannot list — a \
             function value, an override, a trait slot, or a body it cannot read",
        )
    } else if unrecorded.contains(&f.id) {
        (
            Outcome::Declined(Blocker::CallerNotRecorded),
            "a caller's body is not one the solve records — an unmodelled shape, an async \
             frame, a carried generic, or a lambda body",
        )
    } else {
        (
            Outcome::Applied(Reason::CallerEntryFact),
            "every call into the function is one the solve records, so an entry fact may \
             be concluded",
        )
    }
}

/// File one function's sealing verdict, naming the caller set it was reached
/// over. A verdict about a whole function names the function, never a node: no
/// node here carries the premise.
fn file(function: FunctionId, outcome: Outcome, detail: &'static str, scope: &'static str) {
    record(move || Decision {
        pass: PASS_NAME,
        function: Some(function),
        node: None,
        subject: Subject::BoundsCheck,
        outcome,
        detail: format!("{detail} ({scope})"),
    });
}

/// A first-order executable: a `main` exists and no call anywhere — in a
/// function body or a lambda body — is indirect or trait-dispatched, so the
/// program's call graph is the one its direct calls draw.
fn is_first_order(program: &HirProgram) -> bool {
    if !program.iter_user_functions().any(|f| f.is_program_entry()) {
        return false;
    }
    let mut scan = DispatchScan { dynamic: false };
    for f in program.iter_user_functions() {
        walk_hir_function(&mut scan, f);
    }
    // Lambda bodies live outside `functions`, and the HIR walker treats a
    // `Lambda` node as a leaf, so their calls are reachable only from here: a
    // walk of the user functions alone would call a program first-order while an
    // indirect or trait-dispatched call sits in a lambda body.
    for lambda in &program.lambdas {
        walk_hir_lambda(&mut scan, lambda);
    }
    !scan.dynamic
}

/// Whether any call seen so far is indirect or trait-dispatched.
struct DispatchScan {
    dynamic: bool,
}

impl HirVisit for DispatchScan {
    fn visit_expr(&mut self, e: &HirExpr) {
        if let HirExprKind::Call(c) = &e.kind {
            if matches!(
                c.target,
                HirCallTarget::Indirect(_) | HirCallTarget::TraitMethod { .. }
            ) {
                self.dynamic = true;
            }
        }
        walk_hir_expr(self, e);
    }
}

/// Every function directly called from a body the consumer does not record, and from
/// every lambda body (no consumer records those).
///
/// A template body is skipped: it is emitted by no one, and its monomorphised
/// instances carry the same calls as bodies of their own.
fn callees_of_unrecorded_bodies(
    program: &HirProgram,
    table: &MethodTable,
    recorded: RecordedCallers<'_>,
) -> HashSet<FunctionId> {
    let mut scan = CalleeScan {
        table,
        out: HashSet::new(),
    };
    for f in program.iter_user_functions() {
        if f.is_template_body {
            continue;
        }
        let is_recorded = match recorded {
            RecordedCallers::EveryBody => true,
            RecordedCallers::Only(ids) => ids.contains(&f.id),
        };
        if !is_recorded {
            walk_hir_function(&mut scan, f);
        }
    }
    for lambda in &program.lambdas {
        walk_hir_lambda(&mut scan, lambda);
    }
    scan.out
}

struct CalleeScan<'a> {
    table: &'a MethodTable,
    out: HashSet<FunctionId>,
}

impl HirVisit for CalleeScan<'_> {
    fn visit_expr(&mut self, e: &HirExpr) {
        if let HirExprKind::Call(c) = &e.kind {
            if let Some(fid) = self.table.callee(c) {
                self.out.insert(fid);
            }
        }
        walk_hir_expr(self, e);
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::expr::{CallEffect, HirCallExpr, HirCallTarget, HirExpr, HirExprKind};
    use axle_hir::program::{HirFunction, HirLambda, HirProgram};
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
    use axle_hir_core::ids::{HirNodeId, LambdaId, LocalId};
    use axle_hir_core::ty::HirType;

    use super::{Blocker, Outcome, Reason, RecordedCallers, SealedCallees};
    use crate::hir_analyses::relational::methods::MethodTable;
    use crate::hir_analyses::relational::PASS_NAME;

    fn node(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::Unit, kind)
    }

    /// An `Indirect` call — the callee is a function value the walk cannot name,
    /// so no specific function is marked as its target.
    fn indirect_call() -> HirExpr {
        node(HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Indirect(Box::new(node(HirExprKind::Local(LocalId::new(0))))),
            args: Vec::new(),
            callee_span: Span::dummy(),
            effect: CallEffect::default(),
        }))
    }

    fn body_with(expr: HirExpr) -> HirBlock {
        HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(expr), Span::dummy())],
            Span::dummy(),
        )
    }

    /// An indirect call reachable only from a lambda body leaves the world
    /// looking first-order when only the user functions are walked, so a function
    /// it may reach is sealed on a call-site list that never listed the lambda.
    /// The lambda-only caller must stand the whole tier down. Without the walk
    /// over `program.lambdas` the world reads first-order and `permits(g)` is
    /// true — the fail-open.
    #[test]
    fn test_indirect_call_in_a_lambda_body_unseals_the_world() {
        let mut program = HirProgram::new();
        let g = program.push_function(HirFunction {
            name: "g".into(),
            body: HirBlock::new(Vec::new(), Span::dummy()),
            ..Default::default()
        });
        program.push_function(HirFunction {
            name: "main".into(),
            body: HirBlock::new(Vec::new(), Span::dummy()),
            ..Default::default()
        });
        program.push_lambda(HirLambda {
            id: LambdaId::new(0),
            params: Vec::new(),
            return_type: HirType::Unit,
            body: body_with(indirect_call()),
            is_async: false,
            span: Span::dummy(),
        });

        let table = MethodTable::build(&program);
        let sealed = SealedCallees::build(&program, &table, RecordedCallers::EveryBody);
        assert!(
            !sealed.is_first_order(),
            "an indirect call in a lambda body makes the world not first-order"
        );
        assert!(
            !sealed.permits(g),
            "a function an unenumerated lambda call may reach must not be sealed"
        );
    }

    /// The gate's verdict is filed under the relational pass name, anchored on
    /// the function it is about and never on an invented node — so a reader can
    /// reach it from `axle_why fn:<name>`.
    #[test]
    fn test_build_files_a_sealed_verdict_naming_the_function() {
        let mut program = HirProgram::new();
        let g = program.push_function(HirFunction {
            name: "g".into(),
            body: HirBlock::new(Vec::new(), Span::dummy()),
            ..Default::default()
        });
        program.push_function(HirFunction {
            name: "main".into(),
            body: HirBlock::new(Vec::new(), Span::dummy()),
            ..Default::default()
        });

        let table = MethodTable::build(&program);
        let r = axle_sema_decisions::recorder().expect("a fresh thread is not recording");
        let sealed = SealedCallees::build(&program, &table, RecordedCallers::EveryBody);
        let log = r.take();

        assert!(sealed.permits(g));
        assert!(
            log.iter().any(|d| d.pass == PASS_NAME
                && d.function == Some(g)
                && d.node.is_none()
                && d.outcome == Outcome::Applied(Reason::CallerEntryFact)),
            "a sealed callee files an entry-fact verdict naming the function"
        );
    }

    /// An exported callee cannot be sealed — no walk lists a caller outside this
    /// compilation — and the refusal says so rather than leaving the reader to
    /// infer it from an absent verdict.
    #[test]
    fn test_build_files_an_exported_callee_as_refused() {
        let mut program = HirProgram::new();
        let g = program.push_function(HirFunction {
            name: "g".into(),
            body: HirBlock::new(Vec::new(), Span::dummy()),
            c_export: true,
            ..Default::default()
        });
        program.push_function(HirFunction {
            name: "main".into(),
            body: HirBlock::new(Vec::new(), Span::dummy()),
            ..Default::default()
        });

        let table = MethodTable::build(&program);
        let r = axle_sema_decisions::recorder().expect("a fresh thread is not recording");
        let sealed = SealedCallees::build(&program, &table, RecordedCallers::EveryBody);
        let log = r.take();

        assert!(!sealed.permits(g));
        assert!(
            log.iter().any(|d| d.function == Some(g)
                && d.outcome == Outcome::Declined(Blocker::CalleeIsExported)),
            "an exported callee files its refusal"
        );
    }
}
