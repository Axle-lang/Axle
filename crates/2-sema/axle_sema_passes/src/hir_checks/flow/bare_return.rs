//! **E0009 missing return value** — a bare `return;` in a non-void
//! function.
//!
//! Only invoked from `flow::check` for functions whose declared return
//! type is non-Unit. The visitor walks every `return` statement and
//! flags the ones with no expression.

use axle_hir::program::HirFunction;
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_stmt, HirVisit};

use crate::error::SemanticError;

/// Walk one function body and emit E0009 for every `return;` whose
/// surrounding function expects a value.
pub(super) fn check_function(f: &HirFunction, errors: &mut Vec<SemanticError>) {
    BareReturnChecker { errors }.visit_block(&f.body);
}

struct BareReturnChecker<'a> {
    errors: &'a mut Vec<SemanticError>,
}

impl<'a> HirVisit for BareReturnChecker<'a> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if matches!(stmt.kind, HirStmtKind::Return(None)) {
            self.errors
                .push(SemanticError::missing_return_value(stmt.span));
        }
        walk_hir_stmt(self, stmt);
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{FunctionId, HirNodeId};
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::HirFunctionKind;

    use axle_hir::expr::{HirExpr, HirExprKind};
    use axle_hir::stmt::{HirBlock, HirStmt};

    use super::*;
    use crate::error::ErrorCode;
    use crate::tests::analyze_code_recovering;

    fn sp() -> Span {
        Span::dummy()
    }

    /// `check_function` is only invoked for non-void functions, so the
    /// declared return type here is `i32`.
    fn fun(body: HirBlock) -> HirFunction {
        HirFunction {
            kind: HirFunctionKind::Free,
            id: FunctionId::new(0),
            name: "f".into(),
            params: vec![],
            return_type: HirType::I32,
            body,
            span: sp(),
            ..Default::default()
        }
    }

    fn check(body: HirBlock) -> Vec<SemanticError> {
        let mut errors = Vec::new();
        check_function(&fun(body), &mut errors);
        errors
    }

    /// `return;` (no value) in a non-void function fires E0009.
    #[test]
    fn test_bare_return_value_less_in_non_void_reports_e0009() {
        let body = HirBlock::new(vec![HirStmt::new(HirStmtKind::Return(None), sp())], sp());
        let errs = check(body);
        assert_eq!(errs.len(), 1);
        assert_eq!(errs[0].code, ErrorCode::E0009);
    }

    /// `return expr;` carries a value, so the bare-return check is
    /// silent (return-type compatibility is a separate check).
    #[test]
    fn test_bare_return_with_value_is_silent() {
        let ret = HirStmt::new(
            HirStmtKind::Return(Some(HirExpr::new(
                HirNodeId::new(1),
                sp(),
                HirType::I32,
                HirExprKind::IntLiteral(0),
            ))),
            sp(),
        );
        let body = HirBlock::new(vec![ret], sp());
        assert!(check(body).is_empty());
    }

    fn source_refusals(source: &str) -> Vec<SemanticError> {
        analyze_code_recovering(source).1
    }

    fn e0009_count(errors: &[SemanticError]) -> usize {
        errors.iter().filter(|e| e.code == ErrorCode::E0009).count()
    }

    /// A bare `return;` inside a loop body is found by the walk, which
    /// descends into the loop, not only into the function's top level.
    #[test]
    fn test_bare_return_inside_a_for_body_in_non_void_reports_once() {
        let source = r#"fn clamp(n : i32) : i32 {
    for (i of 0..3) {
        if (i > 1) { return; }
    }
    return n;
}
fn main() : i32 { return 0; }
"#;
        let errors = source_refusals(source);
        assert_eq!(e0009_count(&errors), 1, "{errors:?}");
    }

    #[test]
    fn test_bare_return_inside_a_while_body_in_non_void_reports_once() {
        let source = r#"fn clamp(n : i32) : i32 {
    while (n > 0) { return; }
    return n;
}
fn main() : i32 { return 0; }
"#;
        let errors = source_refusals(source);
        assert_eq!(e0009_count(&errors), 1, "{errors:?}");
    }

    /// A void function's `return;` is its normal exit, so the check, which
    /// runs only for non-unit functions, leaves it alone.
    #[test]
    fn test_bare_return_in_void_function_is_accepted() {
        let source = r#"fn tick(n : i32) : void {
    if (n < 0) { return; }
}
fn main() : i32 { return 0; }
"#;
        let errors = source_refusals(source);
        assert_eq!(e0009_count(&errors), 0, "{errors:?}");
    }
}
