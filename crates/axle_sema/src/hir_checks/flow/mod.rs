//! Control-flow validity + reachability checks.
//!
//! Organized as one file per rule:
//!
//! - [`bool_condition`] — **E0001** non-bool condition on `if` /
//!   `while` / `do-while` / `for` (technically a type rule; the
//!   eventual home is `check/types/cond.rs`).
//! - [`break_continue`] — **E0008** / **E0013** `break` /
//!   `continue` outside a loop or `switch`.
//! - [`bare_return`] — **E0009** missing return value (a bare
//!   `return;` in a non-void function).
//! - [`reachable_return`] — **E0001** missing return statement (a
//!   non-void function whose body doesn't end on every path with a
//!   `return` / `throw` / tail-expression).
//! - [`definite_assignment`] — **E0010** read of a local that is
//!   uninitialised on every path reaching the read (a `let x : T;`
//!   never assigned before use). Guards the codegen invariant that a
//!   `Direct` local always carries an initialiser.
//!
//! `return e;` *type* compatibility is **not** here; that's
//! `return_type::ReturnTypeChecker`.

pub mod bare_return;
pub mod bool_condition;
pub mod break_continue;
pub mod definite_assignment;
pub mod reachable_return;

use crate::error::SemanticError;
use axle_hir::HirProgram;

/// Run every control-flow rule against `program`. Mirrors the
/// loop in `return_type::check`; called alongside it from
/// `build_with_ctx`.
pub(crate) fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    for f in program.iter_user_functions() {
        // An `abstract fn` is a bodyless contract — it never executes,
        // so the control-flow rules (missing return, bare return, …)
        // don't apply. The override obligation is enforced by
        // `abstract_methods` instead.
        if f.is_abstract {
            continue;
        }
        if is_non_unit(&f.return_type) {
            bare_return::check_function(f, errors);
            reachable_return::check_function(f, &program.types, errors);
        }
        break_continue::check_function(f, errors);
        bool_condition::check_function(f, &program.types, errors);
        // Init-before-use applies to every function regardless of its
        // return type — an uninitialised read in a `void` function
        // ICEs codegen just the same.
        definite_assignment::check_function(f, errors);
    }
}

/// `true` when the declared return type genuinely demands a returned
/// value — i.e. it is neither `Unit` nor `Error`. `HirType::Error` is the
/// placeholder for a return-type sub-tree that was already diagnosed
/// upstream; short-circuiting it here keeps the missing-return / bare-
/// return rules from stacking a spurious E0001 on top of the original
/// error (the same `Error` short-circuit the rest of `flow` already
/// applies — `bool_condition`, `match_expr` exhaustiveness).
fn is_non_unit(ty: &axle_hir::HirType) -> bool {
    !matches!(ty, axle_hir::HirType::Unit | axle_hir::HirType::Error)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ErrorCode;
    use axle_diagnostics::Span;
    use axle_hir::{HirBlock, HirFunction, HirProgram, HirType};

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
