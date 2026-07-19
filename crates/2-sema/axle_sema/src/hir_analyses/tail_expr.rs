//! Per-function "implicit tail expression returns a value" analysis.
//!
//! Stamps [`axle_hir::HirFunction::tail_expr_returns`]: `true` when the
//! body ends in an implicit tail expression (`body.result`) whose value
//! must be routed into a real `ret` because both the declared
//! `return_type` and the promoted `effective_return_type` are non-Unit.
//! Codegen's `lower_body` reads the field instead of re-deriving the
//! shape — "sema decides, codegen reads" (CONV-001).
//!
//! Entry invariant: `main_signature::run` has stamped
//! `effective_return_type` (this analysis reads it — `void main`
//! promoted to `i32 main` still keeps the user-declared `return_type`
//! at `Unit`, so the tail of `fn main() : void { … }` is a statement,
//! not a return value). Exit invariant: every function carries its
//! final `tail_expr_returns`.

use axle_hir::{HirProgram, HirType};

/// Stamp `tail_expr_returns` on every function in `program`.
pub(crate) fn run(program: &mut HirProgram) {
    for f in program.functions.iter_mut() {
        f.tail_expr_returns = f.body.result.is_some()
            && !matches!(f.return_type, HirType::Unit)
            && !matches!(f.effective_return_type, HirType::Unit);
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::{HirBlock, HirExpr, HirExprKind, HirFunction, HirNodeId, HirProgram, HirType};

    fn tail_expr(ty: HirType) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            ty,
            HirExprKind::IntLiteral(1),
        )
    }

    fn fn_with_tail(return_type: HirType, tail: Option<HirExpr>) -> HirFunction {
        let mut body = HirBlock::new(Vec::new(), Span::dummy());
        body.result = tail.map(Box::new);
        HirFunction {
            return_type: return_type.clone(),
            effective_return_type: return_type,
            body,
            ..Default::default()
        }
    }

    #[test]
    fn test_tail_expr_non_unit_tail_returns_true() {
        let mut p = HirProgram::new();
        p.push_function(fn_with_tail(HirType::I32, Some(tail_expr(HirType::I32))));
        super::run(&mut p);
        assert!(p.functions[0].tail_expr_returns);
    }

    #[test]
    fn test_tail_expr_unit_return_stays_false() {
        // `fn main() : void { println(...) }` — the tail is a
        // statement evaluated for effect, not a return value.
        let mut p = HirProgram::new();
        p.push_function(fn_with_tail(HirType::Unit, Some(tail_expr(HirType::Unit))));
        super::run(&mut p);
        assert!(!p.functions[0].tail_expr_returns);
    }

    #[test]
    fn test_tail_expr_no_tail_result_stays_false() {
        let mut p = HirProgram::new();
        p.push_function(fn_with_tail(HirType::I32, None));
        super::run(&mut p);
        assert!(!p.functions[0].tail_expr_returns);
    }
}
