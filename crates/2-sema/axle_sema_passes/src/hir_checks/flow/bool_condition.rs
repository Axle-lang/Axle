//! **E0001 non-bool condition** on `if` / `while` / `do-while` / `for`.
//!
//! Surfaced through a [`HirVisit`] walk that fires [`require_bool`] on every
//! condition expression. Strictly speaking this is a typing rule, but it ships
//! under `flow/` because the same walk already visits every control-flow
//! construct that owns a condition.

use axle_hir_core::ids::TypeId;
use axle_hir_core::ty::HirType;

use axle_hir::expr::HirExpr;
use axle_hir::pretty::pretty_type;
use axle_hir::program::{HirFunction, HirTypeDef};
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_stmt, HirVisit};

use crate::error::SemanticError;

/// Walk one function body and emit `E0001` for every non-bool
/// condition.
pub(super) fn check_function(
    f: &HirFunction,
    types: &[(TypeId, HirTypeDef)],
    errors: &mut Vec<SemanticError>,
) {
    BoolConditionChecker { errors, types }.visit_block(&f.body);
}

struct BoolConditionChecker<'a> {
    errors: &'a mut Vec<SemanticError>,
    types: &'a [(TypeId, HirTypeDef)],
}

impl<'a> HirVisit for BoolConditionChecker<'a> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        match &stmt.kind {
            HirStmtKind::If(i) => {
                require_bool(&i.condition, ConditionKeyword::If, self.types, self.errors)
            }
            HirStmtKind::While(w) => require_bool(
                &w.condition,
                ConditionKeyword::While,
                self.types,
                self.errors,
            ),
            HirStmtKind::DoWhile(dw) => require_bool(
                &dw.condition,
                ConditionKeyword::DoWhile,
                self.types,
                self.errors,
            ),
            HirStmtKind::ForLoop(fl) => {
                if let Some(c) = &fl.condition {
                    require_bool(c, ConditionKeyword::For, self.types, self.errors);
                }
            }
            HirStmtKind::VariableDecl(_)
            | HirStmtKind::Expression(_)
            | HirStmtKind::Return(_)
            | HirStmtKind::ForOf(_)
            | HirStmtKind::Break
            | HirStmtKind::Continue
            | HirStmtKind::Throw(_)
            | HirStmtKind::TryCatch(_)
            | HirStmtKind::Synchronized(_)
            | HirStmtKind::Defer(_)
            | HirStmtKind::Free(_)
            | HirStmtKind::FreeArray { .. }
            | HirStmtKind::ReclaimSlot { .. }
            | HirStmtKind::StringFree(_)
            | HirStmtKind::MutexDestroy(_)
            | HirStmtKind::CloseStdlibHandle { .. }
            | HirStmtKind::CancelFutureHandle { .. }
            | HirStmtKind::StackDtor { .. }
            | HirStmtKind::DropOwnedObject { .. }
            | HirStmtKind::DropTraitObject { .. }
            | HirStmtKind::DropEnumPayload { .. }
            | HirStmtKind::DropArray { .. }
            | HirStmtKind::DropClosureEnv { .. }
            | HirStmtKind::SuperCall(_)
            | HirStmtKind::Block(_)
            | HirStmtKind::LeaveTry(_)
            | HirStmtKind::ArrayFill(_)
            | HirStmtKind::ArrayCopy(_)
            | HirStmtKind::ArrayMove(_)
            | HirStmtKind::NestedItem(_)
            | HirStmtKind::Error => {}
        }
        walk_hir_stmt(self, stmt);
    }
}

/// The statement owning a condition, as the diagnostic spells it.
#[derive(Clone, Copy)]
enum ConditionKeyword {
    If,
    While,
    DoWhile,
    For,
}

impl ConditionKeyword {
    fn spelling(self) -> &'static str {
        match self {
            Self::If => "if",
            Self::While => "while",
            Self::DoWhile => "do-while",
            Self::For => "for",
        }
    }
}

fn require_bool(
    expr: &HirExpr,
    keyword: ConditionKeyword,
    types: &[(TypeId, HirTypeDef)],
    errors: &mut Vec<SemanticError>,
) {
    // `HirType::Error` is the placeholder for an already-diagnosed condition;
    // short-circuit it so a second "condition must be bool" does not cascade on
    // the root cause — the `Error` short-circuit the rest of `flow` applies.
    if !matches!(expr.ty, HirType::Bool | HirType::Error) {
        errors.push(SemanticError::non_bool_condition(
            keyword.spelling(),
            &pretty_type(types, &expr.ty),
            expr.span,
        ));
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{FunctionId, HirNodeId};
    use axle_hir_core::verdict::HirFunctionKind;

    use axle_hir::expr::HirExprKind;
    use axle_hir::stmt::{
        HirBlock, HirDoWhileStmt, HirElse, HirForLoopStmt, HirIfStmt, HirStmt, HirWhileStmt,
    };

    use super::*;
    use crate::error::ErrorCode;

    fn sp() -> Span {
        Span::dummy()
    }

    fn cond(ty: HirType) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), sp(), ty, HirExprKind::IntLiteral(0))
    }

    fn fun(body: HirBlock) -> HirFunction {
        HirFunction {
            kind: HirFunctionKind::Free,
            id: FunctionId::new(0),
            name: "f".into(),
            params: vec![],
            return_type: HirType::Unit,
            body,
            span: sp(),
            ..Default::default()
        }
    }

    fn check(body: HirBlock) -> Vec<SemanticError> {
        let mut errors = Vec::new();
        check_function(&fun(body), &[], &mut errors);
        errors
    }

    fn while_stmt(condition: HirExpr) -> HirStmt {
        HirStmt::new(
            HirStmtKind::While(HirWhileStmt {
                condition,
                body: HirBlock::new(vec![], sp()),
                bounds_prechecks: Vec::new(),
                meta: Default::default(),
            }),
            sp(),
        )
    }

    /// A `while` with a non-bool (`i32`) condition fires E0001.
    #[test]
    fn test_bool_condition_while_int_cond_reports_e0001() {
        let errs = check(HirBlock::new(vec![while_stmt(cond(HirType::I32))], sp()));
        assert_eq!(errs.len(), 1);
        assert_eq!(errs[0].code, ErrorCode::E0001);
    }

    /// A `while` with a genuine bool condition is accepted silently.
    #[test]
    fn test_bool_condition_while_bool_cond_is_silent() {
        let errs = check(HirBlock::new(vec![while_stmt(cond(HirType::Bool))], sp()));
        assert!(errs.is_empty(), "bool condition must pass, got {:?}", errs);
    }

    /// An `if` with a non-bool (`String`) condition fires E0001.
    #[test]
    fn test_bool_condition_if_string_cond_reports_e0001() {
        let if_stmt = HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: cond(HirType::String),
                then_block: HirBlock::new(vec![], sp()),
                else_arm: None,
            }),
            sp(),
        );
        let errs = check(HirBlock::new(vec![if_stmt], sp()));
        assert_eq!(errs.len(), 1);
        assert_eq!(errs[0].code, ErrorCode::E0001);
    }

    /// A condition whose type already resolved to `HirType::Error` (its
    /// sub-expression was diagnosed upstream) must NOT cascade a second
    /// E0001 "condition must be bool, found <type error>" on top of the root
    /// cause — the `Error` short-circuit suppresses it.
    #[test]
    fn test_bool_condition_error_typed_cond_no_cascade() {
        let errs = check(HirBlock::new(vec![while_stmt(cond(HirType::Error))], sp()));
        assert!(
            errs.is_empty(),
            "an already-errored condition type must not cascade E0001, got {:?}",
            errs
        );
    }

    /// A `do-while` with a non-bool condition fires E0001.
    #[test]
    fn test_bool_condition_do_while_int_cond_reports_e0001() {
        let dw = HirStmt::new(
            HirStmtKind::DoWhile(HirDoWhileStmt {
                body: HirBlock::new(vec![], sp()),
                condition: cond(HirType::I32),
                meta: Default::default(),
            }),
            sp(),
        );
        let errs = check(HirBlock::new(vec![dw], sp()));
        assert_eq!(errs.len(), 1);
        assert_eq!(errs[0].code, ErrorCode::E0001);
    }

    /// A C-style `for` with a non-bool condition fires E0001; the
    /// optional condition slot is what carries the type.
    #[test]
    fn test_bool_condition_for_int_cond_reports_e0001() {
        let fl = HirStmt::new(
            HirStmtKind::ForLoop(HirForLoopStmt {
                init: None,
                condition: Some(cond(HirType::I32)),
                update: None,
                body: HirBlock::new(vec![], sp()),
                meta: Default::default(),
                bounds_prechecks: Vec::new(),
            }),
            sp(),
        );
        let errs = check(HirBlock::new(vec![fl], sp()));
        assert_eq!(errs.len(), 1);
        assert_eq!(errs[0].code, ErrorCode::E0001);
    }

    /// A C-style `for` with no condition (the `for (;;)` form) is
    /// silent — there is nothing to type-check.
    #[test]
    fn test_bool_condition_for_no_cond_is_silent() {
        let fl = HirStmt::new(
            HirStmtKind::ForLoop(HirForLoopStmt {
                init: None,
                condition: None,
                update: None,
                body: HirBlock::new(vec![], sp()),
                meta: Default::default(),
                bounds_prechecks: Vec::new(),
            }),
            sp(),
        );
        let errs = check(HirBlock::new(vec![fl], sp()));
        assert!(
            errs.is_empty(),
            "no-condition for must pass, got {:?}",
            errs
        );
    }

    /// An `if` with a `bool` condition is accepted silently.
    #[test]
    fn test_bool_condition_if_bool_cond_is_silent() {
        let if_stmt = HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: cond(HirType::Bool),
                then_block: HirBlock::new(vec![], sp()),
                else_arm: None,
            }),
            sp(),
        );
        let errs = check(HirBlock::new(vec![if_stmt], sp()));
        assert!(errs.is_empty(), "bool condition must pass, got {:?}", errs);
    }

    /// A `do-while` with a `bool` condition is accepted silently.
    #[test]
    fn test_bool_condition_do_while_bool_cond_is_silent() {
        let dw = HirStmt::new(
            HirStmtKind::DoWhile(HirDoWhileStmt {
                body: HirBlock::new(vec![], sp()),
                condition: cond(HirType::Bool),
                meta: Default::default(),
            }),
            sp(),
        );
        let errs = check(HirBlock::new(vec![dw], sp()));
        assert!(errs.is_empty(), "bool condition must pass, got {:?}", errs);
    }

    /// A C-style `for` with a `bool` condition is accepted silently.
    #[test]
    fn test_bool_condition_for_bool_cond_is_silent() {
        let fl = HirStmt::new(
            HirStmtKind::ForLoop(HirForLoopStmt {
                init: None,
                condition: Some(cond(HirType::Bool)),
                update: None,
                body: HirBlock::new(vec![], sp()),
                meta: Default::default(),
                bounds_prechecks: Vec::new(),
            }),
            sp(),
        );
        let errs = check(HirBlock::new(vec![fl], sp()));
        assert!(errs.is_empty(), "bool condition must pass, got {:?}", errs);
    }

    /// The `else if` arm is a nested `if` statement, and its condition is checked
    /// like one at the top level: the outer `bool` condition does not shelter it.
    #[test]
    fn test_bool_condition_else_if_int_cond_reports_e0001() {
        let inner = HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: cond(HirType::I32),
                then_block: HirBlock::new(vec![], sp()),
                else_arm: None,
            }),
            sp(),
        );
        let outer = HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: cond(HirType::Bool),
                then_block: HirBlock::new(vec![], sp()),
                else_arm: Some(HirElse::ElseIf(Box::new(inner))),
            }),
            sp(),
        );
        let errs = check(HirBlock::new(vec![outer], sp()));
        assert_eq!(errs.len(), 1, "{:?}", errs);
        assert_eq!(errs[0].code, ErrorCode::E0001);
    }

    /// A `while` nested in another `while`'s body is reached through the walk,
    /// so its non-bool condition is refused as well.
    #[test]
    fn test_bool_condition_while_nested_in_a_while_body_is_checked() {
        let outer = HirStmt::new(
            HirStmtKind::While(HirWhileStmt {
                condition: cond(HirType::Bool),
                body: HirBlock::new(vec![while_stmt(cond(HirType::I32))], sp()),
                bounds_prechecks: Vec::new(),
                meta: Default::default(),
            }),
            sp(),
        );
        let errs = check(HirBlock::new(vec![outer], sp()));
        assert_eq!(errs.len(), 1, "{:?}", errs);
        assert_eq!(errs[0].code, ErrorCode::E0001);
    }

    /// The diagnostic names the statement that owns the condition, so a
    /// `do-while` is not reported as a plain `while`.
    #[test]
    fn test_bool_condition_do_while_message_names_do_while() {
        let dw = HirStmt::new(
            HirStmtKind::DoWhile(HirDoWhileStmt {
                body: HirBlock::new(vec![], sp()),
                condition: cond(HirType::I32),
                meta: Default::default(),
            }),
            sp(),
        );
        let errs = check(HirBlock::new(vec![dw], sp()));
        assert!(
            errs[0]
                .message
                .contains("condition of this `do-while` must be `bool`"),
            "{}",
            errs[0].message
        );
    }

    /// A condition already typed as the error type was diagnosed upstream, so a
    /// `for` over it must not add a second condition error.
    #[test]
    fn test_bool_condition_for_error_typed_cond_no_cascade() {
        let fl = HirStmt::new(
            HirStmtKind::ForLoop(HirForLoopStmt {
                init: None,
                condition: Some(cond(HirType::Error)),
                update: None,
                body: HirBlock::new(vec![], sp()),
                meta: Default::default(),
                bounds_prechecks: Vec::new(),
            }),
            sp(),
        );
        let errs = check(HirBlock::new(vec![fl], sp()));
        assert!(errs.is_empty(), "{:?}", errs);
    }
}
