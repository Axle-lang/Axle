//! Whether the call graph a program's direct calls draw is the whole of it.
//!
//! The premise every interprocedural tier of the relational analysis rests on: a
//! callee may assume at entry what all its callers prove, only where all of them
//! can be listed.
//!
//! Entry: the program, read-only. Exit: one [`CallWorld`]. It errs towards
//! [`CallWorld::Open`], which costs an elision and never removes a guard.

use axle_hir::expr::{HirCallTarget, HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::visitor::{walk_hir_expr, walk_hir_function, HirVisit};

/// Whether the direct calls of the program are all of its calls.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum CallWorld {
    /// A `main` exists and no call anywhere is indirect or trait-dispatched, so the
    /// call graph is the one the direct calls draw.
    FirstOrder,
    /// Some call may reach a body nothing names: no call-site list is complete.
    Open,
}

impl CallWorld {
    pub(crate) fn of(program: &HirProgram) -> Self {
        let has_entry = program
            .iter_user_functions()
            .any(HirFunction::is_program_entry);
        if !has_entry || program.iter_user_functions().any(DispatchScan::finds_in) {
            return CallWorld::Open;
        }
        CallWorld::FirstOrder
    }
}

/// Whether any call seen so far is indirect or trait-dispatched.
struct DispatchScan {
    dynamic: bool,
}

impl DispatchScan {
    fn finds_in(f: &HirFunction) -> bool {
        let mut scan = DispatchScan { dynamic: false };
        walk_hir_function(&mut scan, f);
        scan.dynamic
    }
}

impl HirVisit for DispatchScan {
    fn visit_expr(&mut self, e: &HirExpr) {
        if let HirExprKind::Call(c) = &e.kind {
            if matches!(
                c.target,
                HirCallTarget::Indirect(_) | HirCallTarget::TraitMethod { .. }
            ) {
                self.dynamic = true;
            }
        }
        walk_hir_expr(self, e);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests;

    fn world_of(code: &str) -> CallWorld {
        CallWorld::of(&tests::analyze_code_uninlined(code))
    }

    #[test]
    fn test_call_world_direct_calls_under_a_main_are_first_order() {
        let code = "fn one() : i32 { return 1; }
fn main() : i32 { return one() - 1; }";
        assert_eq!(world_of(code), CallWorld::FirstOrder);
    }

    #[test]
    fn test_call_world_a_call_through_a_value_opens_the_world() {
        let code = "fn one() : i32 { return 1; }
fn apply(f : () => i32) : i32 { return f(); }
fn main() : i32 { return apply(one) - 1; }";
        assert_eq!(world_of(code), CallWorld::Open);
    }

    #[test]
    fn test_call_world_a_library_without_a_main_is_open() {
        assert_eq!(
            world_of("pub fn one() : i32 { return 1; }"),
            CallWorld::Open
        );
    }
}
