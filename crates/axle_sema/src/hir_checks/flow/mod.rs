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

fn is_non_unit(ty: &axle_hir::HirType) -> bool {
    !matches!(ty, axle_hir::HirType::Unit)
}
