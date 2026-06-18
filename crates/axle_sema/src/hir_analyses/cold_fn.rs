//! Per-function "always throws" analysis.
//!
//! Targets the LLVM `cold` attribute. Populates
//! [`HirProgram::cold_functions`] with every user function whose body
//! leaves the function via `throw` on **every** path — error-reporting
//! helpers (`fn fail(msg) : void { throw new IllegalStateException(msg); }`)
//! that never return normally. Codegen stamps `cold` on these
//! (`functions/declare.rs`), so the optimiser sinks their call sites off
//! the hot path and weights branches reaching them as unlikely.
//!
//! ## Classification rule
//!
//! A function is cold iff [`block_throw_exit`] of its body is
//! `Some(Exit::Throw)` — the first statement that guarantees a function
//! exit does so via `throw`, on every path. A guaranteed `return` (or
//! any non-throw exit) before a throw, or a body that can fall through,
//! is **not** cold.
//!
//! The rule is conservative by construction: `cold` is advisory, so a
//! miss only forgoes a layout hint, never affects correctness. Transitive
//! coldness (a body that unconditionally calls another cold function) is
//! a deliberate follow-up — this pass only sees a syntactic `throw`.

use axle_hir::{HirBlock, HirFunction, HirProgram, HirStmt, HirStmtKind};

#[cfg(test)]
use axle_hir::{HirExpr, HirExprKind, HirIfStmt, HirNodeId, HirThrowStmt, HirType};

pub(crate) fn run(program: &mut HirProgram) {
    let cold: Vec<_> = program
        .iter_user_functions()
        .filter(|f| always_throws(f))
        .map(|f| f.id)
        .collect();
    program.cold_functions.extend(cold);
}

/// How a block / statement leaves the enclosing function, when it does
/// so on every path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Exit {
    /// Every path exits via `throw`.
    Throw,
    /// Every path exits, but at least one does so without throwing
    /// (a `return`, or a divergent infinite loop).
    Other,
}

fn always_throws(f: &HirFunction) -> bool {
    block_throw_exit(&f.body) == Some(Exit::Throw)
}

/// The exit behaviour of `block`: `Some(Exit::Throw)` when every path
/// leaves via `throw`, `Some(Exit::Other)` when every path exits but
/// not all by throwing, `None` when control can fall through the block.
///
/// Scans statements in order: the first one that *guarantees* an exit
/// decides the block's exit kind (subsequent statements are
/// unreachable). A block with no guaranteed-exit statement falls
/// through (its tail value, if any, is a normal return).
fn block_throw_exit(block: &HirBlock) -> Option<Exit> {
    block.stmts.iter().find_map(stmt_throw_exit)
}

fn stmt_throw_exit(stmt: &HirStmt) -> Option<Exit> {
    match &stmt.kind {
        HirStmtKind::Throw(_) => Some(Exit::Throw),
        HirStmtKind::Return(_) | HirStmtKind::Break | HirStmtKind::Continue => Some(Exit::Other),
        HirStmtKind::Block(b) => block_throw_exit(b),
        HirStmtKind::If(i) => {
            let then_exit = block_throw_exit(&i.then_block);
            let else_exit = match (&i.else_block, &i.else_if) {
                (Some(b), _) => block_throw_exit(b),
                (None, Some(ei)) => stmt_throw_exit(ei),
                // No `else` — the `if` can fall through, so it never
                // guarantees an exit on its own.
                (None, None) => None,
            };
            match (then_exit, else_exit) {
                (Some(Exit::Throw), Some(Exit::Throw)) => Some(Exit::Throw),
                // Both arms exit, but not both by throw → at least one
                // path returns normally.
                (Some(_), Some(_)) => Some(Exit::Other),
                // At least one arm can fall through.
                _ => None,
            }
        }
        // Every other statement either cannot guarantee a function exit
        // (loops with a reachable fall-through, expression/decl/cleanup
        // statements) or is a non-`throw` construct. Treating them as
        // "no guaranteed exit here" keeps the scan moving to the next
        // statement; a body that never hits a guaranteed `throw` is
        // simply not cold. Enumerated with a wildcard intentionally —
        // this is a conservative predicate, not a codegen dispatcher,
        // and a new non-exit `HirStmtKind` defaults to the sound answer.
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_diagnostics::Span;

    fn sp() -> Span {
        Span::dummy()
    }

    fn dummy_expr() -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Unit,
            HirExprKind::NullLiteral,
        )
    }

    fn throw() -> HirStmt {
        HirStmt::new(
            HirStmtKind::Throw(HirThrowStmt {
                value: dummy_expr(),
                thrown_class: None,
            }),
            sp(),
        )
    }

    fn ret() -> HirStmt {
        HirStmt::new(HirStmtKind::Return(None), sp())
    }

    /// A statement that neither throws nor exits — falls through.
    fn fallthrough() -> HirStmt {
        HirStmt::new(HirStmtKind::Block(HirBlock::new(vec![], sp())), sp())
    }

    fn block(stmts: Vec<HirStmt>) -> HirBlock {
        HirBlock::new(stmts, sp())
    }

    fn if_stmt(then: HirBlock, els: Option<HirBlock>) -> HirStmt {
        HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: dummy_expr(),
                then_block: then,
                else_block: els,
                else_if: None,
            }),
            sp(),
        )
    }

    #[test]
    fn bare_throw_is_cold() {
        assert_eq!(block_throw_exit(&block(vec![throw()])), Some(Exit::Throw));
    }

    #[test]
    fn bare_return_is_not_cold() {
        assert_eq!(block_throw_exit(&block(vec![ret()])), Some(Exit::Other));
    }

    #[test]
    fn statement_before_throw_still_cold() {
        // A leading non-exit statement (logging, a decl) doesn't stop
        // the scan reaching the guaranteed `throw`.
        assert_eq!(
            block_throw_exit(&block(vec![fallthrough(), throw()])),
            Some(Exit::Throw)
        );
    }

    #[test]
    fn if_both_arms_throw_is_cold() {
        let s = if_stmt(block(vec![throw()]), Some(block(vec![throw()])));
        assert_eq!(block_throw_exit(&block(vec![s])), Some(Exit::Throw));
    }

    #[test]
    fn if_one_arm_returns_is_not_cold() {
        let s = if_stmt(block(vec![throw()]), Some(block(vec![ret()])));
        assert_eq!(block_throw_exit(&block(vec![s])), Some(Exit::Other));
    }

    #[test]
    fn guarded_throw_then_return_is_not_cold() {
        // `if (c) { throw; } return;` — the `if` has no `else`, so it
        // falls through to the `return`: a normal exit exists.
        let guard = if_stmt(block(vec![throw()]), None);
        assert_eq!(
            block_throw_exit(&block(vec![guard, ret()])),
            Some(Exit::Other)
        );
    }

    #[test]
    fn empty_body_falls_through() {
        assert_eq!(block_throw_exit(&block(vec![])), None);
    }
}
