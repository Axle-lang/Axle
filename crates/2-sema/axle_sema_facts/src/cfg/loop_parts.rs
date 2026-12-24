//! The parts of one loop and the order the language runs them in.
//!
//! A flow check walks a loop as a cycle of test, body and update. Which end of
//! the cycle the test sits on, and whether the test can end the loop at all, is
//! a fact about the language, so it is decided here once and every walker reads
//! it: a `do … while` runs its body before its first test, every other loop
//! tests first, and a missing or literal-`true` test never ends the loop.
//!
//! A walker that put a `do … while` test first would read a binding the body
//! has not yet re-initialised, and refuse a program the language accepts.
//!
//! # Where a jump of the loop is written
//!
//! The loop's `break` and `continue` targets enclose its **body** alone. A jump
//! written in the test or the update — or in a `for`'s init, which runs once
//! before the cycle — leaves the *enclosing* loop, as the lowered program does:
//! codegen opens the loop's two targets around the body and evaluates the
//! other parts outside them. A walker that counted such a jump as this loop's
//! would send its state to an exit the program never takes.

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::stmt::{
    HirBlock, HirDoWhileStmt, HirForLoopStmt, HirForOfStmt, HirStmtKind, HirWhileStmt,
};

/// Which end of a loop's cycle runs its test.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TestOrder {
    /// `while`, `for`, `for … of`: the test runs before the body, so the body
    /// may run zero times.
    BeforeBody,
    /// `do … while`: the body runs once before the test.
    AfterBody,
}

/// Whether the test of a loop can end it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoopExit {
    /// The test can fail, so control can leave through it.
    ByTest,
    /// The test is absent or a literal `true`: only a `break` leaves.
    OnlyByBreak,
}

/// The test, body and update of one loop, with the order they run in.
#[derive(Debug, Clone, Copy)]
pub struct LoopParts<'a> {
    /// The expression re-evaluated every turn: a condition, or a `for … of`
    /// iterable. `None` for a `for (;;)`.
    pub test: Option<&'a HirExpr>,
    /// The statements that repeat — the one part this loop's own `break` and
    /// `continue` are written in.
    pub body: &'a HirBlock,
    /// The expression run at the latch, after the body: a `for`'s update.
    pub update: Option<&'a HirExpr>,
    /// Which end of the cycle runs the test.
    pub order: TestOrder,
    /// Whether the test can end the loop.
    pub exit: LoopExit,
}

impl<'a> LoopParts<'a> {
    /// The parts of `stmt` when it is a loop.
    pub fn of(stmt: &'a HirStmtKind) -> Option<Self> {
        match stmt {
            HirStmtKind::While(w) => Some(Self::of_while(w)),
            HirStmtKind::DoWhile(dw) => Some(Self::of_do_while(dw)),
            HirStmtKind::ForLoop(fl) => Some(Self::of_for(fl)),
            HirStmtKind::ForOf(fo) => Some(Self::of_for_of(fo)),
            _ => None,
        }
    }

    /// A `while` loop.
    pub fn of_while(w: &'a HirWhileStmt) -> Self {
        Self::tested_first(Some(&w.condition), &w.body, None)
    }

    /// A `do … while` loop: its body runs before its first test.
    pub fn of_do_while(dw: &'a HirDoWhileStmt) -> Self {
        LoopParts {
            order: TestOrder::AfterBody,
            ..Self::tested_first(Some(&dw.condition), &dw.body, None)
        }
    }

    /// A C-style `for`; its `init` runs once before the cycle and is not a part.
    pub fn of_for(fl: &'a HirForLoopStmt) -> Self {
        Self::tested_first(fl.condition.as_ref(), &fl.body, fl.update.as_ref())
    }

    /// A `for … of`: the iterable is the test, and it can always run out.
    pub fn of_for_of(fo: &'a HirForOfStmt) -> Self {
        LoopParts {
            exit: LoopExit::ByTest,
            ..Self::tested_first(Some(&fo.iterable), &fo.body, None)
        }
    }

    fn tested_first(
        test: Option<&'a HirExpr>,
        body: &'a HirBlock,
        update: Option<&'a HirExpr>,
    ) -> Self {
        let exit = match test {
            Some(HirExpr {
                kind: HirExprKind::BoolLiteral(true),
                ..
            })
            | None => LoopExit::OnlyByBreak,
            Some(_) => LoopExit::ByTest,
        };
        LoopParts {
            test,
            body,
            update,
            order: TestOrder::BeforeBody,
            exit,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::analyze_code;

    fn loops_of(body: &str) -> Vec<(TestOrder, LoopExit)> {
        let source = format!("fn probe(n : i64) : i64 {{\n{body}\n    return n;\n}}\n");
        let hir = analyze_code(&source).expect("compiles");
        let probe = hir
            .functions
            .iter()
            .find(|f| f.name == "probe")
            .expect("probe");
        probe
            .body
            .stmts
            .iter()
            .filter_map(|stmt| {
                let parts = LoopParts::of(&stmt.kind)?;
                Some((parts.order, parts.exit))
            })
            .collect()
    }

    #[test]
    fn test_loop_parts_do_while_tests_after_the_body() {
        let loops = loops_of("    var i : i64 = 0;\n    do { i = i + 1; } while (i < n);");
        assert_eq!(loops, vec![(TestOrder::AfterBody, LoopExit::ByTest)]);
    }

    #[test]
    fn test_loop_parts_while_tests_first_and_a_true_test_never_ends_it() {
        let loops = loops_of(
            "    var i : i64 = 0;\n    while (i < n) { i = i + 1; }\n    while (true) { break; }\n    for (;;) { break; }",
        );
        assert_eq!(
            loops,
            vec![
                (TestOrder::BeforeBody, LoopExit::ByTest),
                (TestOrder::BeforeBody, LoopExit::OnlyByBreak),
                (TestOrder::BeforeBody, LoopExit::OnlyByBreak),
            ]
        );
    }
}
