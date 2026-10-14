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

use std::collections::HashSet;

use axle_hir::visitor::{walk_hir_expr, HirVisit};
use axle_hir::{
    walk_hir_function, walk_hir_lambda, FunctionId, HirCallTarget, HirExpr, HirExprKind, HirProgram,
};

use crate::hir_analyses::enumerated_calls::EnumeratedCalls;
use crate::hir_analyses::relational::methods::MethodTable;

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
            return Self {
                first_order,
                sealed: HashSet::new(),
            };
        }
        let enumerated = EnumeratedCalls::build(program);
        let unrecorded = callees_of_unrecorded_bodies(program, table, recorded);
        // A C-exported function is callable by code outside this compilation, which
        // no walk of the program can list.
        let sealed = program
            .functions
            .iter()
            .filter(|f| !f.c_export && enumerated.complete(f.id) && !unrecorded.contains(&f.id))
            .map(|f| f.id)
            .collect();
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
    use axle_hir::{
        CallEffect, HirBlock, HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirFunction,
        HirLambda, HirNodeId, HirProgram, HirStmt, HirStmtKind, HirType, LambdaId, LocalId,
    };

    use super::{RecordedCallers, SealedCallees};
    use crate::hir_analyses::relational::methods::MethodTable;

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
}
