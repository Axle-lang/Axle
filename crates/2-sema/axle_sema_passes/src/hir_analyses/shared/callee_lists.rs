//! The functions each body of a program calls by name, and the bodies calling each
//! function, derived once.
//!
//! Role: a pass that revisits the same bodies tour after tour asks two things of
//! each — "does it call a function that now has a summary" and "did a summary it
//! reads change". Both are questions about the **set of named callees**, which a
//! tour never alters, so the walk that finds them is done once here instead of
//! once per tour.
//!
//! A target resolves through [`HirProgram::resolve_call_fid`], the door the call
//! sites of the same pass resolve through. It indexes the same `(class, method)`
//! slot table the summaries of `range` are read by, so the set found here is the
//! set a summary can be read for.
//!
//! Entry invariant: built from the program before the first tour, whose function
//! table is append-only, so the function at position `i` has id `i`. Exit
//! invariant: the entry of a function lists the callees of its body, sorted and
//! without repeats; a target that names no single body (a trait slot, an indirect
//! call) is absent. A lambda's body is a function of its own, hoisted out of the one
//! that writes it: what it calls is listed under the hoisted function.

use std::collections::HashMap;

use axle_hir_core::ids::FunctionId;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::HirProgram;
use axle_hir::stmt::HirBlock;
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, HirVisit};

/// Per function, the named callees of its body.
pub(in crate::hir_analyses) struct CalleeLists {
    by_function: Vec<Vec<FunctionId>>,
}

impl CalleeLists {
    /// Walk every body of `program` once.
    pub(in crate::hir_analyses) fn of(program: &HirProgram) -> Self {
        Self {
            by_function: program
                .functions
                .iter()
                .map(|f| CalleeCollector::named_in(program, &f.body))
                .collect(),
        }
    }

    /// The callees of `function`, or `None` for a function this table was not
    /// built for. A caller reads `None` as "unknown" and does the work, never as
    /// "calls nothing".
    pub(in crate::hir_analyses) fn callees_of(
        &self,
        function: FunctionId,
    ) -> Option<&[FunctionId]> {
        self.by_function.get(function.0 as usize).map(Vec::as_slice)
    }
}

/// Per function, the functions whose body calls it by name: [`CalleeLists`] read
/// the other way.
///
/// A pass that asks what the callers of one function pass reads those bodies and
/// no other. Whether they are *all* its callers is another question, the one
/// [`EnumeratedCalls`](super::enumerated_calls::EnumeratedCalls) answers.
pub(in crate::hir_analyses) struct CallerLists {
    by_callee: HashMap<FunctionId, Vec<FunctionId>>,
}

impl CallerLists {
    /// Walk every body of `program` once.
    pub(in crate::hir_analyses) fn of(program: &HirProgram) -> Self {
        let callees = CalleeLists::of(program);
        let mut by_callee: HashMap<FunctionId, Vec<FunctionId>> = HashMap::new();
        for (caller, named) in program.functions.iter().zip(&callees.by_function) {
            for &callee in named {
                by_callee.entry(callee).or_default().push(caller.id);
            }
        }
        Self { by_callee }
    }

    /// The functions calling `callee` by name, in program order; empty when none
    /// does.
    pub(in crate::hir_analyses) fn callers_of(&self, callee: FunctionId) -> &[FunctionId] {
        self.by_callee.get(&callee).map_or(&[], Vec::as_slice)
    }
}

struct CalleeCollector<'a> {
    program: &'a HirProgram,
    found: Vec<FunctionId>,
}

impl CalleeCollector<'_> {
    /// The distinct functions `body` calls by name, sorted.
    fn named_in(program: &HirProgram, body: &HirBlock) -> Vec<FunctionId> {
        let mut collector = CalleeCollector {
            program,
            found: Vec::new(),
        };
        walk_hir_block(&mut collector, body);
        collector.found.sort_unstable();
        collector.found.dedup();
        collector.found
    }
}

impl HirVisit for CalleeCollector<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Call(call) = &expr.kind {
            self.found
                .extend(self.program.resolve_call_fid(&call.target));
        }
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, TypeId};
    use axle_hir_core::ty::HirType;

    use axle_hir::expr::{HirCallExpr, HirCallTarget};
    use axle_hir::program::HirFunction;
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

    use super::*;

    const CALLEE: u32 = 1;
    const UNKNOWN_FUNCTION: u32 = 9;

    fn call_to(target: HirCallTarget, node: u32) -> HirStmt {
        let span = Span::new(0, 1);
        let call = HirExpr::new(
            HirNodeId::new(node),
            span,
            HirType::I64,
            HirExprKind::Call(HirCallExpr {
                target,
                args: Vec::new(),
                callee_span: span,
                effect: Default::default(),
            }),
        );
        HirStmt::new(HirStmtKind::Expression(call), span)
    }

    /// A body that calls the same function twice and enters a constructor, which
    /// names no function body of its own.
    fn caller() -> HirFunction {
        let span = Span::new(0, 1);
        HirFunction {
            body: HirBlock::new(
                vec![
                    call_to(HirCallTarget::Function(FunctionId::new(CALLEE)), 10),
                    call_to(HirCallTarget::Function(FunctionId::new(CALLEE)), 11),
                    call_to(HirCallTarget::Constructor(TypeId::new(0)), 12),
                ],
                span,
            ),
            ..Default::default()
        }
    }

    #[test]
    fn test_callee_lists_names_each_callee_once_and_skips_a_constructor() {
        let mut program = HirProgram::new();
        program.push_function(caller());
        program.push_function(HirFunction::default());
        let lists = CalleeLists::of(&program);
        assert_eq!(
            lists.callees_of(FunctionId::new(0)),
            Some(&[FunctionId::new(CALLEE)][..])
        );
        assert_eq!(lists.callees_of(FunctionId::new(CALLEE)), Some(&[][..]));
    }

    /// A function the table was not built for is unknown, not a function that
    /// calls nothing.
    #[test]
    fn test_callee_lists_function_past_the_table_is_unknown() {
        let mut program = HirProgram::new();
        program.push_function(caller());
        let lists = CalleeLists::of(&program);
        assert_eq!(lists.callees_of(FunctionId::new(UNKNOWN_FUNCTION)), None);
    }

    /// Every body naming a function is found from it, once however many times it
    /// calls, and a function nobody names has no caller.
    #[test]
    fn test_caller_lists_names_each_calling_body_once_in_program_order() {
        let mut program = HirProgram::new();
        let first = program.push_function(caller());
        let callee = program.push_function(HirFunction::default());
        let second = program.push_function(caller());
        assert_eq!(callee, FunctionId::new(CALLEE));

        let lists = CallerLists::of(&program);
        assert_eq!(lists.callers_of(callee), &[first, second][..]);
        assert_eq!(lists.callers_of(first), &[][..]);
        assert_eq!(lists.callers_of(FunctionId::new(UNKNOWN_FUNCTION)), &[][..]);
    }
}
