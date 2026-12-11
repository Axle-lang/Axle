//! Per-function "implicit tail expression returns a value" analysis.
//!
//! Stamps [`axle_hir::program::HirFunction::tail_expr_returns`]: `true` when the
//! body ends in an implicit tail expression (`body.result`) whose value
//! must be routed into a real `ret` because both the declared
//! `return_type` and the promoted `effective_return_type` are non-Unit —
//! **and the tail itself has a value to route**.
//!
//! That last condition is not a formality. A block's trailing statement is
//! lifted into `result` whatever it is, and a `match` whose arms are blocks
//! yields nothing:
//!
//! ```axle
//! fn tail(m : i32) : i32 {
//!     match m {
//!         7 => { return 70; }
//!         _ => { return 0; }
//!     }
//! }
//! ```
//!
//! Every arm returns, so control never reaches the end of the body and there
//! is no value to hand back — the tail's own type is `Unit`. Stamped `true`,
//! codegen lowers the arms (each emitting its own `ret i32`) and then routes
//! the tail's `Unit` into the function's `ret`, which is `ret i8` against an
//! `i32` signature: a module LLVM refuses. Stamped `false`, the tail is
//! lowered as the statement it is, and the arms' returns are the only exits —
//! or, for a tail that yields nothing *and* does not diverge, the fall-through
//! reaches `emit_default_return` and its `unreachable`, which is the honest
//! answer for a function that runs off the end without a value.
//!
//! Codegen's `lower_body` reads the field instead of re-deriving the
//! shape — "sema decides, codegen reads" (CONV-001).
//!
//! Entry invariant: `main_signature::run` has stamped
//! `effective_return_type` (this analysis reads it — `void main`
//! promoted to `i32 main` still keeps the user-declared `return_type`
//! at `Unit`, so the tail of `fn main() : void { … }` is a statement,
//! not a return value).
//!
//! Exit invariant: every function carries its final `tail_expr_returns`.

use axle_hir_core::ty::HirType;

use axle_hir::expr::HirExpr;
use axle_hir::program::HirProgram;

/// `true` when this tail hands nothing back — its type is `Unit` **and** every
/// path through it exits the function.
///
/// Both halves. A `Unit` type alone is not enough: a `match` with one arm that
/// returns and one that yields a value is typed `Unit` too, and it does have a
/// value on the second arm. Reading only the type would make that one a
/// statement and drop the value — trading a build that stops for a program that
/// runs off the end of a function, which is the wrong direction to be wrong in.
/// Divergence alone is not enough either: a tail that both diverges and is
/// typed by a value arm has a value to route.
fn yields_nothing(tail: &HirExpr) -> bool {
    matches!(tail.ty, HirType::Unit) && tail.diverges()
}

/// Stamp `tail_expr_returns` on every function in `program`.
pub(crate) fn run(program: &mut HirProgram) {
    for f in program.functions.iter_mut() {
        let returns = f
            .body
            .result
            .as_ref()
            .is_some_and(|tail| !yields_nothing(tail))
            && !matches!(f.return_type, HirType::Unit)
            && !matches!(f.effective_return_type, HirType::Unit);
        f.set_tail_expr_returns(returns);
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::HirNodeId;
    use axle_hir_core::ty::HirType;

    use axle_hir::expr::{HirExpr, HirExprKind};
    use axle_hir::pattern::HirPattern;
    use axle_hir::program::{HirFunction, HirProgram};
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

    fn tail_expr(ty: HirType) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            ty,
            HirExprKind::IntLiteral(1),
        )
    }

    /// `match x { _ => { return 1; } }` — one arm, and it exits.
    fn all_arms_return(ty: HirType) -> HirExpr {
        match_tail(ty, vec![returning_arm()])
    }

    /// `match x { _ => { return 1; } _ => 22 }` — one arm exits, one yields.
    fn one_arm_returns(ty: HirType) -> HirExpr {
        match_tail(ty, vec![returning_arm(), yielding_arm()])
    }

    fn match_tail(ty: HirType, arms: Vec<axle_hir::expr::HirMatchArm>) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            ty,
            HirExprKind::Match(axle_hir::expr::HirMatch {
                scrutinee: Box::new(tail_expr(HirType::I32)),
                arms,
            }),
        )
    }

    fn arm(body: HirExpr) -> axle_hir::expr::HirMatchArm {
        axle_hir::expr::HirMatchArm {
            pattern: HirPattern::Wildcard,
            guard: None,
            body,
            span: Span::dummy(),
        }
    }

    fn returning_arm() -> axle_hir::expr::HirMatchArm {
        let body = axle_hir::stmt::HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Return(Some(tail_expr(HirType::I32))),
                Span::dummy(),
            )],
            Span::dummy(),
        );
        arm(HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Unit,
            HirExprKind::Block(Box::new(body)),
        ))
    }

    fn yielding_arm() -> axle_hir::expr::HirMatchArm {
        arm(tail_expr(HirType::I32))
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

    /// A `match` whose arms all return: the tail is `Unit`-typed *and* every
    /// path exits, so the value the signature asks for is produced by the arms
    /// and never by the tail. Stamped `true`, codegen emitted `ret i8` against
    /// an `i32` signature and LLVM refused the module.
    #[test]
    fn test_tail_expr_diverging_unit_tail_in_a_value_function_stays_false() {
        let mut p = HirProgram::new();
        p.push_function(fn_with_tail(
            HirType::I32,
            Some(all_arms_return(HirType::Unit)),
        ));
        super::run(&mut p);
        assert!(
            !p.functions[0].tail_expr_returns,
            "a tail that exits on every path has no value to return"
        );
    }

    /// The half that keeps the type from answering alone. A `match` with one
    /// arm that returns and one that yields is `Unit`-typed too, and it *does*
    /// hand back a value on the second arm — so it stays a tail expression.
    /// Made a statement, that value is dropped and the function runs off its
    /// own end: a silent wrong answer where the alternative is a build that
    /// stops.
    #[test]
    fn test_tail_expr_unit_tail_that_can_yield_stays_true() {
        let mut p = HirProgram::new();
        p.push_function(fn_with_tail(
            HirType::I32,
            Some(one_arm_returns(HirType::Unit)),
        ));
        super::run(&mut p);
        assert!(
            p.functions[0].tail_expr_returns,
            "an arm that falls through has a value the tail must route"
        );
    }

    #[test]
    fn test_tail_expr_no_tail_result_stays_false() {
        let mut p = HirProgram::new();
        p.push_function(fn_with_tail(HirType::I32, None));
        super::run(&mut p);
        assert!(!p.functions[0].tail_expr_returns);
    }

    /// A function declared `Unit` and promoted to a value signature (the `void main`
    /// case) keeps its tail as a statement, so the value tail is not routed.
    #[test]
    fn test_tail_expr_void_declared_function_promoted_to_value_stays_false() {
        let mut f = fn_with_tail(HirType::Unit, Some(tail_expr(HirType::I32)));
        f.effective_return_type = HirType::I32;
        let mut p = HirProgram::new();
        p.push_function(f);
        super::run(&mut p);
        assert!(
            !p.functions[0].tail_expr_returns,
            "the declared return is Unit, so the tail is a statement"
        );
    }

    /// The mirror case: a value-declared function whose effective signature has
    /// been demoted to `Unit` routes nothing from its tail.
    #[test]
    fn test_tail_expr_value_declared_function_with_unit_effective_type_stays_false() {
        let mut f = fn_with_tail(HirType::I32, Some(tail_expr(HirType::I32)));
        f.effective_return_type = HirType::Unit;
        let mut p = HirProgram::new();
        p.push_function(f);
        super::run(&mut p);
        assert!(
            !p.functions[0].tail_expr_returns,
            "the effective return is Unit, so there is no value to route"
        );
    }
}
