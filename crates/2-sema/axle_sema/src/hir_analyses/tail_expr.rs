//! Per-function "implicit tail expression returns a value" analysis.
//!
//! Stamps [`axle_hir::HirFunction::tail_expr_returns`]: `true` when the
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
        f.tail_expr_returns = f
            .body
            .result
            .as_ref()
            .is_some_and(|tail| !matches!(tail.ty, HirType::Unit))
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

    /// A tail that yields nothing cannot be routed into a non-Unit `ret`. The
    /// shape is a `match` whose arms are all blocks: every arm returns, so the
    /// value the signature asks for is produced by the arms and never by the
    /// tail. Stamped `true`, codegen emitted `ret i8` against an `i32`
    /// signature and LLVM refused the module.
    #[test]
    fn test_tail_expr_unit_tail_in_a_value_function_stays_false() {
        let mut p = HirProgram::new();
        p.push_function(fn_with_tail(HirType::I32, Some(tail_expr(HirType::Unit))));
        super::run(&mut p);
        assert!(
            !p.functions[0].tail_expr_returns,
            "a tail with no value has none to return"
        );
    }

    #[test]
    fn test_tail_expr_no_tail_result_stays_false() {
        let mut p = HirProgram::new();
        p.push_function(fn_with_tail(HirType::I32, None));
        super::run(&mut p);
        assert!(!p.functions[0].tail_expr_returns);
    }
}
