//! **E0793** — a `mut` struct parameter of a function that has no caller
//! storage to write.
//!
//! `mut p : S` on a struct is the caller's own storage: the callee writes it in
//! place. A constructor is handed its arguments by the allocation site, an
//! `async fn` owns them in its frame, an `extern "C"` function receives a
//! record by value, a lambda is called through a signature that carries no
//! passing, and a spawned task runs on a copy the launching frame may not
//! outlive.
//!
//! `param_passing` keeps the by-value convention for all of them, so
//! the body would write a copy and the caller's value would stay as it was,
//! with nothing said.
//!
//! An argument that names no storage (`bump(make())`) is not refused: the
//! value is a temporary nobody else holds, so a write to it is lost by
//! construction and by intent.
//!
//! Entry: `param_passing` has stamped every parameter. Exit: every `mut`
//! struct parameter left in the program is the storage of a caller.

use axle_common::OwnershipKind;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::HirFunctionKind;

use axle_hir::expr::{HirCallExpr, HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirParameter, HirProgram};
use axle_hir::visitor::{walk_hir_expr, HirVisit};

use crate::error::SemanticError;

/// Run the rule on one user function: its own declaration, then the launches
/// its body makes.
pub(crate) fn check_function(
    program: &HirProgram,
    f: &HirFunction,
    errors: &mut Vec<SemanticError>,
) {
    let contract = MutStructContract { program };
    contract.check_declaration(f, errors);
    let mut sites = CallSites {
        contract: &contract,
        errors,
    };
    sites.visit_block(&f.body);
}

/// Why a function cannot hand a `mut` struct parameter its caller's storage.
#[derive(Clone, Copy)]
enum NoCallerStorage {
    Constructor,
    AsyncFn,
    ExternC,
    Lambda,
}

struct MutStructContract<'a> {
    program: &'a HirProgram,
}

impl MutStructContract<'_> {
    /// Whether `param` is declared `mut` over a struct held by value.
    fn is_mut_struct(&self, param: &HirParameter) -> bool {
        param.ownership == OwnershipKind::Mutable
            && matches!(&param.ty, HirType::User(id) if self.program.is_struct_type(*id))
    }

    /// E0793 for each `mut` struct parameter of a function that keeps the
    /// by-value convention.
    fn check_declaration(&self, f: &HirFunction, errors: &mut Vec<SemanticError>) {
        let Some(why) = Self::no_caller_storage(f) else {
            return;
        };
        for param in f.params.iter().filter(|p| self.is_mut_struct(p)) {
            let error = match why {
                NoCallerStorage::Constructor => {
                    SemanticError::mut_struct_param_in_constructor(&param.name, &f.name, f.span)
                }
                NoCallerStorage::AsyncFn => {
                    SemanticError::mut_struct_param_in_async_fn(&param.name, &f.name, f.span)
                }
                NoCallerStorage::ExternC => {
                    SemanticError::mut_struct_param_in_extern_fn(&param.name, &f.name, f.span)
                }
                NoCallerStorage::Lambda => {
                    SemanticError::mut_struct_param_in_lambda(&param.name, f.span)
                }
            };
            errors.push(error);
        }
    }

    /// The reason `f` takes every struct by value, or `None` when a `mut`
    /// struct parameter of `f` is its caller's storage.
    fn no_caller_storage(f: &HirFunction) -> Option<NoCallerStorage> {
        if matches!(
            f.kind,
            HirFunctionKind::Constructor { .. } | HirFunctionKind::Destructor { .. }
        ) {
            return Some(NoCallerStorage::Constructor);
        }
        if f.is_async || f.async_frame.is_some() {
            return Some(NoCallerStorage::AsyncFn);
        }
        if f.is_native || f.c_export {
            return Some(NoCallerStorage::ExternC);
        }
        if f.closure_env.is_some() {
            return Some(NoCallerStorage::Lambda);
        }
        None
    }

    /// The `mut` struct parameters of the callee `call` names, each with the
    /// argument bound to it. The receiver is left out: a `mut self` method on a
    /// temporary is a value computed and discarded, which is its caller's to
    /// write, and the read-only rule already covers a borrowed receiver.
    fn mut_struct_arguments<'a>(
        &'a self,
        call: &'a HirCallExpr,
    ) -> impl Iterator<Item = (&'a HirParameter, &'a HirExpr)> {
        self.program
            .bound_value_arguments(call)
            .filter(|(param, _)| self.is_mut_struct(param))
    }

    /// The name of the function `call` reaches, for a diagnostic.
    fn callee_name<'a>(&'a self, call: &'a HirCallExpr) -> &'a str {
        self.program
            .resolve_call_fid(&call.target)
            .map_or("the callee", |fid| self.program.function(fid).name.as_str())
    }
}

struct CallSites<'a, 'p> {
    contract: &'a MutStructContract<'p>,
    errors: &'a mut Vec<SemanticError>,
}

impl CallSites<'_, '_> {
    /// E0793 for a launch whose target declares a `mut` struct parameter.
    fn check_launch(&mut self, launched: &HirExpr, at: &HirExpr) {
        let HirExprKind::Call(call) = &launched.kind else {
            return;
        };
        let function = self.contract.callee_name(call);
        if let Some((param, _)) = self.contract.mut_struct_arguments(call).next() {
            self.errors.push(SemanticError::mut_struct_param_spawned(
                function,
                &param.name,
                at.span,
            ));
        }
    }
}

impl HirVisit for CallSites<'_, '_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Spawn(spawn) = &expr.kind {
            self.check_launch(&spawn.call, expr);
        }
        walk_hir_expr(self, expr);
    }
}

/// Source-level checks of the `mut` struct rule: the refusal first, then the
/// accepted shapes beside it, so the acceptances cannot pass on a program that
/// never reached this check.
#[cfg(test)]
mod source_tests {
    use crate::error::ErrorCode;
    use crate::tests::{accepts, refusals};

    const MUT_STRUCT_IN_A_CONSTRUCTOR: &str = r#"
struct P { x : i32; }

class Holder {
    v : i32;
    constructor(mut p : P) { p.x = 9; self.v = p.x; }
}

fn main() : i32 {
    var a = P { x : 1 };
    let h : Holder = new Holder(mut a);
    return a.x;
}
"#;

    const MUT_STRUCT_IN_A_FREE_FUNCTION: &str = r#"
struct P { x : i32; }

fn bump(mut p : P) : void {
    p.x = p.x + 1;
}

fn main() : i32 {
    var a = P { x : 1 };
    bump(mut a);
    return a.x;
}
"#;

    const BY_VALUE_STRUCT_IN_A_CONSTRUCTOR: &str = r#"
struct P { x : i32; }

class Holder {
    pub(file) v : i32;
    constructor(p : P) { self.v = p.x; }
}

fn main() : i32 {
    let a = P { x : 1 };
    let h : Holder = new Holder(a);
    return h.v;
}
"#;

    /// The constructor writes its copy and the caller's `a` stays as it was, so
    /// every diagnostic the source draws is the no-caller-storage one.
    #[test]
    fn test_mut_struct_param_of_a_constructor_is_refused_as_e0793() {
        let codes = refusals(MUT_STRUCT_IN_A_CONSTRUCTOR);
        assert!(!codes.is_empty(), "the constructor must be refused");
        assert!(
            codes.iter().all(|code| *code == ErrorCode::E0793),
            "{codes:?}"
        );
    }

    /// A free function is handed its caller's storage, so the same `mut` struct
    /// parameter that a constructor refuses is accepted here.
    #[test]
    fn test_mut_struct_param_of_a_free_function_is_accepted() {
        assert!(
            accepts(MUT_STRUCT_IN_A_FREE_FUNCTION),
            "{:?}",
            refusals(MUT_STRUCT_IN_A_FREE_FUNCTION)
        );
    }

    /// The by-value struct a constructor takes is a copy by design; only the
    /// `mut` form is the caller's storage the constructor cannot write.
    #[test]
    fn test_struct_param_by_value_in_a_constructor_is_accepted() {
        assert!(
            accepts(BY_VALUE_STRUCT_IN_A_CONSTRUCTOR),
            "{:?}",
            refusals(BY_VALUE_STRUCT_IN_A_CONSTRUCTOR)
        );
    }
}
