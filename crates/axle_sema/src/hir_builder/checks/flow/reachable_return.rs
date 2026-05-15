//! **E0001 missing return statement** — every path through a non-Unit
//! function must end on a `return`, `throw`, or tail expression.
//!
//! `block_terminates` / `stmt_terminates` walk the HIR structurally:
//! a block terminates if any top-level statement is `return` / `throw`,
//! or its last statement structurally terminates (recursively for
//! blocks / `if`-chains), or it carries a tail-expression in
//! `block.result`. The top-level `iter().any` scan stays sound because
//! `block.rs::lower_stmts_with_dead_code_check` already diagnoses
//! anything emitted after a top-level terminator.

use crate::error::SemanticError;
use crate::pretty::pretty_type;
use axle_hir::{HirBlock, HirFunction, HirStmt, HirStmtKind, HirTypeDef, TypeId};

/// Emit `E0001 missing return statement` if the function body
/// doesn't terminate on every path.
pub fn check_function(
    f: &HirFunction,
    types: &[(TypeId, HirTypeDef)],
    errors: &mut Vec<SemanticError>,
) {
    if !block_terminates(&f.body) {
        errors.push(SemanticError::missing_return(
            &f.name,
            &pretty_type(types, &f.return_type),
            f.span,
        ));
    }
}

fn block_terminates(block: &HirBlock) -> bool {
    let stmts = &block.stmts;
    if stmts.is_empty() {
        return block.result.is_some();
    }
    // Any top-level return / throw guarantees the block exits there.
    // Nested returns (inside `if` arms etc.) are not seen here — they
    // are handled recursively via `stmt_terminates` on the last stmt.
    if stmts
        .iter()
        .any(|s| matches!(s.kind, HirStmtKind::Return(_) | HirStmtKind::Throw(_)))
    {
        return true;
    }
    // The early return at the top guards `stmts.is_empty()`, so the
    // `if let Some` is just a defensive shape — no expect() needed.
    if let Some(last) = stmts.last() {
        stmt_terminates(last) || block.result.is_some()
    } else {
        block.result.is_some()
    }
}

fn stmt_terminates(stmt: &HirStmt) -> bool {
    match &stmt.kind {
        HirStmtKind::Return(_) | HirStmtKind::Throw(_) => true,
        HirStmtKind::Block(b) => block_terminates(b),
        HirStmtKind::If(i) => {
            let then_ok = block_terminates(&i.then_block);
            let else_ok = if let Some(b) = &i.else_block {
                block_terminates(b)
            } else if let Some(ei) = &i.else_if {
                stmt_terminates(ei)
            } else {
                false
            };
            then_ok && else_ok
        }
        // Statement-expressions are side-effects only. The block's
        // tail-expression — the implicit return — lives in
        // `HirBlock::result`, not in the statement list.
        HirStmtKind::Expression(_) => false,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::{FunctionId, HirExpr, HirExprKind, HirFunction, HirIfStmt, HirNodeId, HirType};

    fn sp() -> Span {
        Span::dummy()
    }

    fn unit_call_expr() -> HirExpr {
        HirExpr::new(HirNodeId::new(0), sp(), HirType::Unit, HirExprKind::Error)
    }

    fn fun(body: HirBlock) -> HirFunction {
        HirFunction {
            kind: axle_hir::HirFunctionKind::Free,
            id: FunctionId::new(0),
            name: "f".into(),
            params: vec![],
            return_type: HirType::I32,
            body,
            throws: vec![],
            is_async: false,
            is_native: false,
            locals: vec![],
            span: sp(),
            fp_mode: axle_hir::FpMode::default(),
            may_throw: false,
            uses_arena: false,
            ctor_inits_all: false,
            effective_return_type: HirType::Unit,
            inline_hint: axle_hir::InlineHint::default(),
        }
    }

    fn check(body: HirBlock) -> Vec<SemanticError> {
        let mut errors = Vec::new();
        check_function(&fun(body), &[], &mut errors);
        errors
    }

    /// BUG-1 regression — a body whose only stmt is `Expression(_)`
    /// (no `result`) must NOT count as terminating: statement-position
    /// expressions are side-effects only, the implicit-return value
    /// lives in `block.result`. Before the fix, `stmt_terminates`
    /// returned `true` on `Expression(_)`, accepting non-Unit
    /// functions that never returned.
    #[test]
    fn expression_stmt_alone_does_not_terminate_block() {
        let body = HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Expression(unit_call_expr()),
                sp(),
            )],
            sp(),
        );
        let errs = check(body);
        assert!(
            errs.iter().any(|e| e.message.contains("missing a return")),
            "expected missing-return diag, got {:?}",
            errs
        );
    }

    /// Companion: an expression-stmt followed by no tail / return is
    /// still rejected even when several stmts precede it.
    #[test]
    fn trailing_expression_stmt_does_not_terminate() {
        let body = HirBlock::new(
            vec![
                HirStmt::new(HirStmtKind::Expression(unit_call_expr()), sp()),
                HirStmt::new(HirStmtKind::Expression(unit_call_expr()), sp()),
            ],
            sp(),
        );
        let errs = check(body);
        assert!(
            errs.iter().any(|e| e.message.contains("missing a return")),
            "expected missing-return diag, got {:?}",
            errs
        );
    }

    /// `if` whose `then` returns but `else` is absent does NOT
    /// terminate. The top-level `iter().any` scan must not see the
    /// nested `Return` inside the `If` arm and falsely accept the body.
    #[test]
    fn if_only_then_returns_does_not_terminate() {
        let then_block = HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Return(Some(HirExpr::new(
                    HirNodeId::new(1),
                    sp(),
                    HirType::I32,
                    HirExprKind::IntLiteral(1),
                ))),
                sp(),
            )],
            sp(),
        );
        let cond = HirExpr::new(
            HirNodeId::new(2),
            sp(),
            HirType::Bool,
            HirExprKind::BoolLiteral(true),
        );
        let if_stmt = HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: cond,
                then_block,
                else_block: None,
                else_if: None,
            }),
            sp(),
        );
        let body = HirBlock::new(vec![if_stmt], sp());
        let errs = check(body);
        assert!(
            errs.iter().any(|e| e.message.contains("missing a return")),
            "expected missing-return diag, got {:?}",
            errs
        );
    }

    /// Sanity: a body with a top-level `return` IS terminating.
    #[test]
    fn top_level_return_terminates() {
        let body = HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Return(Some(HirExpr::new(
                    HirNodeId::new(0),
                    sp(),
                    HirType::I32,
                    HirExprKind::IntLiteral(0),
                ))),
                sp(),
            )],
            sp(),
        );
        assert!(check(body).is_empty());
    }
}
