//! **E0281** `mut<T>` parameter declared but never mutated.
//!
//! Walks the function body for assignments / compound-assigns /
//! inc-dec whose target is a `HirLValue::Param(id)`, and for a parameter
//! lent on by address (`&p`, the shape `param_passing` gives an argument
//! bound to a `mut` struct parameter), or lent on as an argument the callee
//! takes `mut` (`c.inc()`, `bump(p)`): the callee may write it. Any `mut<T>`
//! parameter whose id never appears as one of these surfaces as E0281.

use std::collections::HashSet;

use axle_hir::visitor::{walk_hir_expr, HirVisit};
use axle_hir::{HirExpr, HirExprKind, HirFunction, HirProgram};

use axle_hir_facts::place::root::{root_binding_of_expr, root_binding_of_lvalue, RootBinding};

use crate::error::SemanticError;

/// Walk one function body and emit E0281 for every `mut<T>`
/// parameter whose binding is never on the LHS of a write.
pub(super) fn check_function(
    program: &HirProgram,
    f: &HirFunction,
    errors: &mut Vec<SemanticError>,
) {
    // The `mut self` receiver is exempt: its mutability is a semantic contract
    // ("this method may mutate the receiver"), not an ordinary `mut<T>` param
    // whose declared mutation must be observed — a `mut self` that happens not
    // to write on every path is not a mistake (as `&mut self` is not in Rust).
    let receiver = f.receiver_param();
    let muts: Vec<_> = f.mut_params().filter(|p| Some(p.id) != receiver).collect();
    if muts.is_empty() {
        return;
    }
    let mut tracker = MutationTracker {
        program,
        mutated: HashSet::new(),
    };
    tracker.visit_block(&f.body);

    for p in muts {
        if !tracker.mutated.contains(&p.id.0) {
            errors.push(SemanticError::mut_param_never_mutated(&p.name, p.span));
        }
    }
}

struct MutationTracker<'a> {
    program: &'a HirProgram,
    mutated: HashSet<u32>,
}

impl HirVisit for MutationTracker<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let Some(lv) = expr.lvalue_write_target() {
            // E0281 is parameter-only; ignore root bindings that
            // bottom out on a `Local`.
            if let Some(RootBinding::Param(root)) = root_binding_of_lvalue(lv) {
                self.mutated.insert(root);
            }
        }
        // Lending the parameter on is a write the callee may perform.
        if let HirExprKind::AddrOf(place) = &expr.kind {
            if let Some(RootBinding::Param(root)) = root_binding_of_expr(place) {
                self.mutated.insert(root);
            }
        }
        if let HirExprKind::Call(call) = &expr.kind {
            for lent in self.program.lent_arguments(call) {
                if let Some(RootBinding::Param(root)) = root_binding_of_expr(lent) {
                    self.mutated.insert(root);
                }
            }
        }
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use axle_common::OwnershipKind;
    use axle_diagnostics::Span;
    use axle_hir::{
        FunctionId, HirAssignExpr, HirBlock, HirExpr, HirExprKind, HirFunctionKind, HirLValue,
        HirNodeId, HirParameter, HirStmt, HirStmtKind, HirType, ParamId, TypeId,
    };

    use super::*;
    use crate::error::ErrorCode;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    /// A single `mut<Box>` parameter `p` at id 0.
    fn mut_param() -> HirParameter {
        HirParameter {
            id: ParamId::new(0),
            name: "p".into(),
            ty: HirType::User(TypeId::new(1)),
            ownership: OwnershipKind::Mutable,
            ..Default::default()
        }
    }

    /// `fn f(mut p : Box) { <stmts> }`.
    fn mut_fn(stmts: Vec<HirStmt>) -> HirFunction {
        HirFunction {
            id: FunctionId::new(0),
            name: "f".into(),
            kind: HirFunctionKind::Free,
            params: vec![mut_param()],
            return_type: HirType::Unit,
            body: HirBlock::new(stmts, sp()),
            span: sp(),
            ..Default::default()
        }
    }

    /// `p = <value>;` — a write whose root binding is the `mut` param.
    fn write_to_param() -> HirStmt {
        let value = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::IntLiteral(0),
        );
        let assign = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Param(ParamId::new(0)),
                value: Box::new(value),
            }),
        );
        HirStmt::new(HirStmtKind::Expression(assign), sp())
    }

    fn run(f: &HirFunction) -> Vec<SemanticError> {
        let mut errors = Vec::new();
        check_function(&HirProgram::new(), f, &mut errors);
        errors
    }

    /// A `mut<T>` parameter written at least once is clean — no E0281.
    #[test]
    fn test_mutate_mut_param_written_is_clean() {
        let errs = run(&mut_fn(vec![write_to_param()]));
        assert!(
            errs.is_empty(),
            "a mutated mut param must pass, got {errs:?}"
        );
    }

    /// A `mut<T>` parameter never written surfaces E0281, naming `p`.
    #[test]
    fn test_mutate_mut_param_never_mutated_emits_e0281() {
        let errs = run(&mut_fn(vec![]));
        assert_eq!(errs.len(), 1, "{errs:?}");
        assert_eq!(errs[0].code, ErrorCode::E0281);
        assert!(errs[0].message.contains('p'), "{:?}", errs[0]);
    }

    /// A function with no `mut` parameter at all never fires E0281 — the
    /// rule is scoped to declared `mut<T>` params.
    #[test]
    fn test_mutate_no_mut_param_is_clean() {
        let f = HirFunction {
            id: FunctionId::new(0),
            name: "f".into(),
            kind: HirFunctionKind::Free,
            params: vec![HirParameter {
                id: ParamId::new(0),
                name: "p".into(),
                ty: HirType::User(TypeId::new(1)),
                ownership: OwnershipKind::Borrowed,
                ..Default::default()
            }],
            return_type: HirType::Unit,
            body: HirBlock::new(vec![], sp()),
            span: sp(),
            ..Default::default()
        };
        assert!(run(&f).is_empty());
    }
}
