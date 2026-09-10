//! Shared driver for the blocking checks.
//!
//! Almost every check walks the same skeleton — iterate the user
//! functions, thread the `Vec<SemanticError>` sink — and re-declares it.
//! [`for_each_user_function`] owns that loop so a check declares only its
//! per-function work; the ordering / scheduling stays in
//! [`super::super::hir_builder::pipeline::checks_schedule`].

use axle_hir::{HirFunction, HirProgram};

use crate::error::SemanticError;

/// Run `check` over every **user** function (skipping `is_native` fns,
/// exactly as [`HirProgram::iter_user_functions`] defines), threading the
/// shared error sink. Stdlib carried bodies (`carried_body`) are NOT
/// skipped here — a check that must ignore them adds that guard itself
/// (see `ownership::check` / `value_trait_use::check`). Replaces the
/// `for f in program.iter_user_functions()` loop the per-function checks
/// each copy.
pub(super) fn for_each_user_function(
    program: &HirProgram,
    errors: &mut Vec<SemanticError>,
    mut check: impl FnMut(&HirFunction, &mut Vec<SemanticError>),
) {
    for f in program.iter_user_functions() {
        check(f, errors);
    }
}
