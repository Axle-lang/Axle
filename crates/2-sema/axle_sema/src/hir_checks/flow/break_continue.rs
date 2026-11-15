//! **E0008 / E0013** `break` / `continue` outside a loop.
//!
//! Walks the function body with a `loop_depth` counter bumped on
//! `while` / `do-while` / `for` / `for-of` bodies; both `break` and
//! `continue` resolve against the innermost loop.
//!
//! A loop's header parts — a `for`'s init / cond / update, a `for-of`'s
//! iterable — are evaluated *around* the body, so a `break` embedded in one
//! belongs to an enclosing loop. They are walked at the outer depth, before the
//! bump; skipping them would let a stray `break` there pass unflagged.

use axle_hir::visitor::{walk_hir_block, walk_hir_stmt, HirVisit};
use axle_hir::{HirFunction, HirStmt, HirStmtKind};

use crate::error::SemanticError;

/// Walk one function body and emit E0008 / E0013 for every stray
/// `break` / `continue`.
pub(super) fn check_function(f: &HirFunction, errors: &mut Vec<SemanticError>) {
    BreakContinueChecker {
        loop_depth: 0,
        errors,
    }
    .visit_block(&f.body);
}

struct BreakContinueChecker<'a> {
    loop_depth: u32,
    errors: &'a mut Vec<SemanticError>,
}

impl<'a> HirVisit for BreakContinueChecker<'a> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        match &stmt.kind {
            HirStmtKind::Break if self.loop_depth == 0 => {
                self.errors
                    .push(SemanticError::break_outside_loop(stmt.span));
            }
            HirStmtKind::Continue if self.loop_depth == 0 => {
                self.errors
                    .push(SemanticError::continue_outside_loop(stmt.span));
            }

            // Bump depth inside loop bodies so nested break/continue
            // resolve against the innermost loop.
            HirStmtKind::While(w) => {
                // The condition belongs to the loop, so a `break` reachable in a
                // block-expr it carries targets this loop — visit it at the inner
                // depth, or a stray break there passes unflagged.
                self.loop_depth += 1;
                self.visit_expr(&w.condition);
                walk_hir_block(self, &w.body);
                self.loop_depth -= 1;
                return;
            }
            HirStmtKind::DoWhile(dw) => {
                self.loop_depth += 1;
                self.visit_expr(&dw.condition);
                walk_hir_block(self, &dw.body);
                self.loop_depth -= 1;
                return;
            }
            HirStmtKind::ForLoop(fl) => {
                // Header parts sit outside this loop's depth (module doc).
                if let Some(init) = &fl.init {
                    self.visit_stmt(init);
                }
                if let Some(cond) = &fl.condition {
                    self.visit_expr(cond);
                }
                if let Some(update) = &fl.update {
                    self.visit_expr(update);
                }
                self.loop_depth += 1;
                walk_hir_block(self, &fl.body);
                self.loop_depth -= 1;
                return;
            }
            HirStmtKind::ForOf(fo) => {
                // The iterable is evaluated around the body too.
                self.visit_expr(&fo.iterable);
                self.loop_depth += 1;
                walk_hir_block(self, &fo.body);
                self.loop_depth -= 1;
                return;
            }

            // Not a loop, so no depth change — descent runs via `walk_hir_stmt`
            // below. `Break`/`Continue` reach here only at `loop_depth > 0` (the
            // guarded arms caught depth 0), i.e. legally nested. Enumerated (not
            // `_`) so a new loop-bearing statement cannot be absorbed without a
            // `loop_depth` bump and flag a nested break as a spurious E0008/E0013.
            HirStmtKind::Break
            | HirStmtKind::Continue
            | HirStmtKind::VariableDecl(_)
            | HirStmtKind::Expression(_)
            | HirStmtKind::Return(_)
            | HirStmtKind::Free(_)
            | HirStmtKind::If(_)
            | HirStmtKind::Block(_)
            | HirStmtKind::ArrayFill(_)
            | HirStmtKind::ArrayCopy(_)
            | HirStmtKind::ArrayMove(_)
            | HirStmtKind::Throw(_)
            | HirStmtKind::TryCatch(_)
            | HirStmtKind::Synchronized(_)
            | HirStmtKind::SuperCall(_)
            | HirStmtKind::Defer(_)
            | HirStmtKind::NestedItem(_)
            | HirStmtKind::FreeArray { .. }
            | HirStmtKind::StringFree(_)
            | HirStmtKind::MutexDestroy(_)
            | HirStmtKind::CloseStdlibHandle { .. }
            | HirStmtKind::CancelFutureHandle { .. }
            | HirStmtKind::ReclaimSlot { .. }
            | HirStmtKind::StackDtor { .. }
            | HirStmtKind::DropOwnedObject { .. }
            | HirStmtKind::DropTraitObject { .. }
            | HirStmtKind::DropEnumPayload { .. }
            | HirStmtKind::DropArray { .. }
            | HirStmtKind::DropClosureEnv { .. }
            | HirStmtKind::Error => {}
        }
        walk_hir_stmt(self, stmt);
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::{
        FunctionId, HirBlock, HirExpr, HirExprKind, HirForLoopStmt, HirForPattern, HirFunctionKind,
        HirNodeId, HirStmt, HirType, HirWhileStmt, LocalId,
    };

    use super::*;
    use crate::error::ErrorCode;
    use crate::tests::analyze_code_recovering;

    fn sp() -> Span {
        Span::dummy()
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
        check_function(&fun(body), &mut errors);
        errors
    }

    fn break_stmt() -> HirStmt {
        HirStmt::new(HirStmtKind::Break, sp())
    }

    fn bool_true() -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Bool,
            HirExprKind::BoolLiteral(true),
        )
    }

    fn while_loop(body: HirBlock) -> HirStmt {
        HirStmt::new(
            HirStmtKind::While(HirWhileStmt {
                condition: bool_true(),
                body,
                bounds_prechecks: Vec::new(),
                meta: Default::default(),
            }),
            sp(),
        )
    }

    /// A `break` at the top level of the function (no enclosing loop)
    /// fires E0008.
    #[test]
    fn test_break_continue_top_level_break_reports_e0008() {
        let errs = check(HirBlock::new(vec![break_stmt()], sp()));
        assert_eq!(errs.len(), 1);
        assert_eq!(errs[0].code, ErrorCode::E0008);
    }

    /// `continue;` inside a loop body resolves to that loop — silent.
    #[test]
    fn test_break_continue_continue_in_loop_is_silent() {
        let body = HirBlock::new(vec![HirStmt::new(HirStmtKind::Continue, sp())], sp());
        let errs = check(HirBlock::new(vec![while_loop(body)], sp()));
        assert!(
            errs.is_empty(),
            "continue in loop must pass, got {:?}",
            errs
        );
    }

    /// A `for` whose `init` carries a `break`, nested inside an outer
    /// `while`: the for-init runs *around* the for body, so it resolves
    /// against the OUTER loop (depth 1) and is silent.
    #[test]
    fn test_break_continue_for_init_break_resolves_to_outer_loop() {
        let inner_for = HirStmt::new(
            HirStmtKind::ForLoop(HirForLoopStmt {
                init: Some(Box::new(break_stmt())),
                condition: None,
                update: None,
                body: HirBlock::new(vec![], sp()),
                meta: Default::default(),
                bounds_prechecks: Vec::new(),
            }),
            sp(),
        );
        let outer = while_loop(HirBlock::new(vec![inner_for], sp()));
        let errs = check(HirBlock::new(vec![outer], sp()));
        assert!(
            errs.is_empty(),
            "for-init break belongs to the enclosing loop, got {:?}",
            errs
        );
    }

    /// Same `for`-init `break` but with NO enclosing loop: the init
    /// runs at depth 0, so the break is stray and fires E0008. This
    /// pins down that the init position is checked *before* the for
    /// body bumps the depth.
    #[test]
    fn test_break_continue_for_init_break_without_outer_loop_reports_e0008() {
        let inner_for = HirStmt::new(
            HirStmtKind::ForLoop(HirForLoopStmt {
                init: Some(Box::new(break_stmt())),
                condition: None,
                update: None,
                body: HirBlock::new(vec![], sp()),
                meta: Default::default(),
                bounds_prechecks: Vec::new(),
            }),
            sp(),
        );
        let errs = check(HirBlock::new(vec![inner_for], sp()));
        assert_eq!(errs.len(), 1);
        assert_eq!(errs[0].code, ErrorCode::E0008);
    }

    /// A `break` embedded in a `for`'s update expression
    /// (`for (;; { break; })`) with NO enclosing loop runs at depth 0,
    /// so it is stray and fires E0008. Pins that the update position is
    /// visited at the outer depth, not skipped.
    #[test]
    fn test_break_continue_for_update_break_without_outer_loop_reports_e0008() {
        let break_block = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Unit,
            HirExprKind::Block(Box::new(HirBlock::new(vec![break_stmt()], sp()))),
        );
        let for_loop = HirStmt::new(
            HirStmtKind::ForLoop(HirForLoopStmt {
                init: None,
                condition: None,
                update: Some(break_block),
                body: HirBlock::new(vec![], sp()),
                meta: Default::default(),
                bounds_prechecks: Vec::new(),
            }),
            sp(),
        );
        let errs = check(HirBlock::new(vec![for_loop], sp()));
        assert_eq!(errs.len(), 1);
        assert_eq!(errs[0].code, ErrorCode::E0008);
    }

    /// A `break` embedded in a `for-of`'s iterable expression — a
    /// block-expr that carries `break` — with NO enclosing loop runs at
    /// depth 0, so it is stray and fires E0008. Pins that the iterable
    /// position is visited at the OUTER depth (mirror of the `for`-init
    /// case), not skipped.
    #[test]
    fn test_break_continue_for_of_iterable_break_without_outer_loop_reports_e0008() {
        let break_block = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Unit,
            HirExprKind::Block(Box::new(HirBlock::new(vec![break_stmt()], sp()))),
        );
        let for_of = HirStmt::new(
            HirStmtKind::ForOf(axle_hir::HirForOfStmt {
                pattern: HirForPattern::Identifier(LocalId::new(0)),
                iterable: break_block,
                body: HirBlock::new(vec![], sp()),
                meta: Default::default(),
                bounds_prechecks: Vec::new(),
                has_outer_continue: false,
            }),
            sp(),
        );
        let errs = check(HirBlock::new(vec![for_of], sp()));
        assert_eq!(errs.len(), 1);
        assert_eq!(errs[0].code, ErrorCode::E0008);
    }

    /// A `break` in a `while` condition (a block-expr carrying it) belongs
    /// to that loop — it resolves to the loop being executed (inner
    /// depth) and is silent. Pins that the condition is visited at the
    /// inner depth, not skipped.
    #[test]
    fn test_break_continue_while_condition_break_resolves_to_loop() {
        let break_block = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Bool,
            HirExprKind::Block(Box::new(HirBlock::new(vec![break_stmt()], sp()))),
        );
        let while_stmt = HirStmt::new(
            HirStmtKind::While(HirWhileStmt {
                condition: break_block,
                body: HirBlock::new(vec![], sp()),
                bounds_prechecks: Vec::new(),
                meta: Default::default(),
            }),
            sp(),
        );
        let errs = check(HirBlock::new(vec![while_stmt], sp()));
        assert!(
            errs.is_empty(),
            "break in the while condition targets the loop, got {:?}",
            errs
        );
    }

    /// A `break` in the body of an inner loop nested in an outer loop
    /// resolves to the innermost loop — silent (both depths bump).
    #[test]
    fn test_break_continue_nested_loop_break_resolves_to_innermost() {
        let inner = while_loop(HirBlock::new(vec![break_stmt()], sp()));
        let outer = while_loop(HirBlock::new(vec![inner], sp()));
        let errs = check(HirBlock::new(vec![outer], sp()));
        assert!(
            errs.is_empty(),
            "nested break resolves to innermost loop, got {:?}",
            errs
        );
    }

    fn source_refusals(source: &str) -> Vec<SemanticError> {
        analyze_code_recovering(source).1
    }

    fn count_of(errors: &[SemanticError], code: ErrorCode) -> usize {
        errors.iter().filter(|e| e.code == code).count()
    }

    /// A `for` that has ended no longer encloses the statement after it, so a
    /// `continue` there is stray.
    #[test]
    fn test_break_continue_after_a_finished_for_loop_reports_e0013() {
        let source = r#"fn f(n : i32) : void {
    for (i of 0..n) { }
    continue;
}
fn main() : i32 { return 0; }
"#;
        let errors = source_refusals(source);
        assert_eq!(count_of(&errors, ErrorCode::E0013), 1, "{errors:?}");
    }

    /// A `break` in the inner loop is bound to it, and the `continue` after it
    /// is bound to the outer `while` — the inner loop's exit restores depth.
    #[test]
    fn test_break_continue_inner_loop_break_then_outer_continue_is_clean() {
        let source = r#"fn f() : void {
    while (true) {
        for (i of 0..2) { break; }
        continue;
    }
}
fn main() : i32 { return 0; }
"#;
        let errors = source_refusals(source);
        assert_eq!(count_of(&errors, ErrorCode::E0008), 0, "{errors:?}");
        assert_eq!(count_of(&errors, ErrorCode::E0013), 0, "{errors:?}");
    }

    /// A `break` under an `if` inside a `for-of` body is bound to that loop.
    #[test]
    fn test_break_continue_break_under_if_in_for_of_body_is_clean() {
        let source = r#"fn f(n : i32) : void {
    for (i of 0..n) {
        if (i > 1) { break; }
    }
}
fn main() : i32 { return 0; }
"#;
        let errors = source_refusals(source);
        assert_eq!(count_of(&errors, ErrorCode::E0008), 0, "{errors:?}");
    }
}

/// Source-level loop-exit refusals, through the real front end.
#[cfg(test)]
mod source_tests {
    use crate::error::ErrorCode;
    use crate::hir_checks::test_support::{accepts, refusals};

    /// The `if` does not open a loop, so the `break` inside it has no target.
    const BREAK_IN_AN_IF_WITH_NO_LOOP: &str = r#"
fn main() : void {
    let x : i32 = 1;
    if (x == 1) {
        break;
    }
}
"#;

    const CONTINUE_WITH_NO_LOOP: &str = r#"
fn main() : void {
    continue;
}
"#;

    const BREAK_UNDER_AN_IF_IN_A_WHILE: &str = r#"
fn count_to_two() : i32 {
    let mut i : i32 = 0;
    while (i < 10) {
        i = i + 1;
        if (i == 2) {
            break;
        }
    }
    return i;
}
fn main() : i32 { return count_to_two(); }
"#;

    const CONTINUE_UNDER_AN_IF_IN_A_WHILE: &str = r#"
fn count_odd() : i32 {
    let mut i : i32 = 0;
    let mut n : i32 = 0;
    while (i < 4) {
        i = i + 1;
        if (i == 2) {
            continue;
        }
        n = n + 1;
    }
    return n;
}
fn main() : i32 { return count_odd(); }
"#;

    #[test]
    fn test_break_continue_break_in_an_if_with_no_loop_is_e0008() {
        assert_eq!(
            refusals(BREAK_IN_AN_IF_WITH_NO_LOOP),
            vec![ErrorCode::E0008]
        );
    }

    #[test]
    fn test_break_continue_continue_with_no_loop_is_e0013() {
        assert_eq!(refusals(CONTINUE_WITH_NO_LOOP), vec![ErrorCode::E0013]);
    }

    #[test]
    fn test_break_continue_break_under_an_if_in_a_while_is_accepted() {
        assert!(
            accepts(BREAK_UNDER_AN_IF_IN_A_WHILE),
            "{:?}",
            refusals(BREAK_UNDER_AN_IF_IN_A_WHILE)
        );
    }

    #[test]
    fn test_break_continue_continue_under_an_if_in_a_while_is_accepted() {
        assert!(
            accepts(CONTINUE_UNDER_AN_IF_IN_A_WHILE),
            "{:?}",
            refusals(CONTINUE_UNDER_AN_IF_IN_A_WHILE)
        );
    }
}
