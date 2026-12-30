//! Control-flow validity checks (reachability, definite assignment, loop
//! exits, branch conditions) — one file per rule, each naming its own `E0xxx`.

pub(super) mod assignment_flow;
pub mod bare_return;
pub mod bool_condition;
pub mod break_continue;
pub mod definite_assignment;
pub mod reachable_return;

use axle_hir_core::ty::HirType;

use axle_hir::program::HirProgram;

use super::harness;
use crate::error::SemanticError;

/// Run every control-flow rule against `program`.
pub(crate) fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    harness::for_each_user_function(program, errors, |f, errors| {
        if is_non_unit(&f.return_type) {
            bare_return::check_function(f, errors);
            reachable_return::check_function(f, &program.types, errors);
        }
        break_continue::check_function(f, errors);
        bool_condition::check_function(f, &program.types, errors);
        // Init-before-use applies to every function regardless of its
        // return type — an uninitialised read in a `void` function
        // ICEs codegen just the same.
        definite_assignment::check_function(f, program, errors);
    });
}

/// `true` when the declared return type genuinely demands a returned
/// value — i.e. it is neither `Unit` nor `Error`.
///
/// [`HirType::Error`] is the placeholder for a return-type sub-tree that was
/// already diagnosed upstream; short-circuiting it here keeps the
/// missing-return / bare- return rules from stacking a spurious E0001 on top of
/// the original error (the same `Error` short-circuit the rest of `flow`
/// already applies — [`bool_condition`], `match_expr` exhaustiveness).
fn is_non_unit(ty: &axle_hir_core::ty::HirType) -> bool {
    !matches!(ty, HirType::Unit | HirType::Error)
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ty::HirType;

    use axle_hir::program::{HirFunction, HirProgram};
    use axle_hir::stmt::HirBlock;

    use super::*;
    use crate::error::ErrorCode;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    /// A function whose return type resolved to `HirType::Error` (its
    /// annotation was already diagnosed) must NOT also trip the
    /// missing-return rule: `is_non_unit` short-circuits `Error`, so no
    /// E0001 cascades on top of the original diagnostic. The body here
    /// is empty (would otherwise be "missing return") to make the
    /// would-be cascade observable.
    #[test]
    fn test_reachable_return_errored_return_type_no_cascade() {
        let f = HirFunction {
            name: "f".into(),
            return_type: HirType::Error,
            body: HirBlock::new(vec![], sp()),
            span: sp(),
            ..Default::default()
        };
        let mut prog = HirProgram::new();
        prog.push_function(f);
        let mut errors = Vec::new();
        check(&prog, &mut errors);
        assert!(
            !errors.iter().any(|e| e.code == ErrorCode::E0001),
            "an errored return type must not cascade E0001, got {:?}",
            errors
        );
    }

    /// The positive counterpart: a genuine non-unit (`i32`) return type
    /// with an empty body still fires the missing-return E0009 — the
    /// short-circuit only skips `Error`, never a real type.
    #[test]
    fn test_reachable_return_real_return_type_still_fires() {
        let f = HirFunction {
            name: "f".into(),
            return_type: HirType::I32,
            body: HirBlock::new(vec![], sp()),
            span: sp(),
            ..Default::default()
        };
        let mut prog = HirProgram::new();
        prog.push_function(f);
        let mut errors = Vec::new();
        check(&prog, &mut errors);
        assert!(
            errors.iter().any(|e| e.code == ErrorCode::E0009),
            "a real non-unit return type with no return must fire E0009, got {:?}",
            errors
        );
    }
}

/// Source-level reachability and return coverage, through the real front end.
#[cfg(test)]
mod source_tests {
    use crate::error::ErrorCode;
    use crate::tests::{accepts, refusals};

    /// The `false` path falls off the end of a function that must return a value.
    const MISSING_RETURN_ON_A_BRANCH: &str = r#"
fn pick(c : bool) : i32 {
    if (c) {
        return 1;
    }
}
fn main() : i32 {
    return pick(true);
}
"#;

    const RETURN_ON_EVERY_BRANCH: &str = r#"
fn pick(c : bool) : i32 {
    if (c) {
        return 1;
    } else {
        return 2;
    }
}
fn main() : i32 {
    return pick(true);
}
"#;

    const STATEMENT_AFTER_RETURN: &str = r#"
fn compute(x : i32) : i32 {
    return x * 2;
    let y : i32 = x + 1;
    return y;
}
fn main() : void {
    let _ : i32 = compute(3);
}
"#;

    /// A `return` inside a loop does not end the function on the path that skips
    /// the loop, so the trailing return is reachable and required.
    const RETURN_INSIDE_A_LOOP_THEN_FALL_THROUGH: &str = r#"
fn first_positive(x : i32) : i32 {
    while (x > 0) {
        return x;
    }
    return 0;
}
fn main() : i32 {
    return first_positive(3);
}
"#;

    #[test]
    fn test_reachable_return_missing_return_on_a_branch_is_e0009() {
        assert_eq!(refusals(MISSING_RETURN_ON_A_BRANCH), vec![ErrorCode::E0009]);
    }

    #[test]
    fn test_reachable_return_return_on_every_branch_is_accepted() {
        assert!(
            accepts(RETURN_ON_EVERY_BRANCH),
            "{:?}",
            refusals(RETURN_ON_EVERY_BRANCH)
        );
    }

    #[test]
    fn test_reachable_return_statement_after_return_is_e0021() {
        let codes = refusals(STATEMENT_AFTER_RETURN);
        assert!(!codes.is_empty(), "the dead statement is refused");
        assert!(codes.iter().all(|c| *c == ErrorCode::E0021), "{codes:?}");
    }

    #[test]
    fn test_reachable_return_return_inside_a_loop_then_fall_through_is_accepted() {
        assert!(
            accepts(RETURN_INSIDE_A_LOOP_THEN_FALL_THROUGH),
            "{:?}",
            refusals(RETURN_INSIDE_A_LOOP_THEN_FALL_THROUGH)
        );
    }
}
