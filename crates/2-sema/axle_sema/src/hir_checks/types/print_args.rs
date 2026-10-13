//! **E0775** — a `print` / `println` argument whose type has no rendering.
//!
//! Each argument of a rendering builtin reaches the typed `axle_printf_*`
//! family, which knows the scalar and pointer shapes and nothing else. Without
//! this rule a value-type `struct`, an `enum`, a tuple or a fixed-size array is
//! accepted and stops codegen with an internal error naming a `HirType` — a
//! message no author can act on, on a program sema accepted.
//!
//! A **check**, not a rule at the call: an argument's type is settled by the
//! end of lowering, and refusing one *during* lowering would abort the pass
//! before the checks that report the real fault run — a `for … of` over an
//! integer left its binding untyped, and the print of that binding reported
//! itself instead of the loop head. `HirType::renders_in_print` carries the
//! set; codegen's `coerce_print_arg` is its twin, kept in step by hand (a
//! variant added to `HirType` breaks both matches, a variant *moved* in only
//! one does not).

use axle_hir::visitor::{walk_hir_block, walk_hir_expr, HirVisit};
use axle_hir::{builtins, HirCallTarget, HirExpr, HirExprKind, HirProgram};

use crate::error::SemanticError;
use crate::hir_checks::harness;
use crate::pretty;

/// Walk every user function and refuse each argument of a rendering builtin
/// whose type has no rendering.
pub(crate) fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    harness::for_each_user_function(program, errors, |f, errors| {
        let mut visitor = PrintArgs { program, errors };
        walk_hir_block(&mut visitor, &f.body);
    });
}

struct PrintArgs<'a> {
    program: &'a HirProgram,
    errors: &'a mut Vec<SemanticError>,
}

impl HirVisit for PrintArgs<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Call(call) = &expr.kind {
            if let HirCallTarget::Builtin(id) = call.target {
                if builtins::is_print_family(id) {
                    self.refuse_unrenderable(&call.args);
                }
            }
        }
        walk_hir_expr(self, expr);
    }
}

impl PrintArgs<'_> {
    /// Report every argument of `call` whose type has no rendering.
    fn refuse_unrenderable(&mut self, args: &[HirExpr]) {
        for arg in args {
            if !arg.ty.renders_in_print() {
                let found = pretty::pretty_type(&self.program.types, &arg.ty);
                self.errors
                    .push(SemanticError::print_unrenderable_type(&found, arg.span));
            }
        }
    }
}
