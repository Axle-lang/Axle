//! The count a `Shared<T>` value raises where it is owned, asked of programs.
//!
//! A name copied from a local that dies in the same body nets to zero, so no count is raised
//! for it. A parameter is owned by its caller, so a copy of it raises one.

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, HirVisit};

use crate::tests::{analyze_code_uninlined, user_fn};

const SHAPES: &str = "class Tag { pub n : i32; Tag(n : i32) { self.n = n; } drop() {} }
";

const NUMBER: &str = "n : i32";
const COUNTED: &str = "a : Shared<Tag>, n : i32";

/// Counts the `RefcountInc` expressions a body holds.
#[derive(Default)]
struct Raises {
    count: usize,
}

impl HirVisit for Raises {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if matches!(expr.kind, HirExprKind::RefcountInc { .. }) {
            self.count += 1;
        }
        walk_hir_expr(self, expr);
    }
}

/// How many counts `job(params)`, whose body is `body`, raises.
fn raises_in_job(params: &str, body: &str) -> usize {
    let source = format!("{SHAPES}fn job({params}) : i32 {{ {body} }}\n");
    let program = analyze_code_uninlined(&source);
    let mut raises = Raises::default();
    walk_hir_block(&mut raises, &user_fn(&program, "job").body);
    raises.count
}

/// The counts of a body whose only parameter is a number.
fn raises_in(body: &str) -> usize {
    raises_in_job(NUMBER, body)
}

/// The counts of a body that also takes a counted handle.
fn raises_in_with_a_handle(body: &str) -> usize {
    raises_in_job(COUNTED, body)
}

/// A name copied from a local that dies in the body raises nothing; the parameter copied
/// the same way raises one.
#[test]
fn test_own_value_alias_of_a_local_nets_to_zero_and_of_a_parameter_raises_one() {
    assert_eq!(
        raises_in("let a = share new Tag(n); let b = a; return b.n;"),
        0
    );
    assert_eq!(raises_in_with_a_handle("let b = a; return b.n;"), 1);
}

/// Two copies of a parameter raise a count each; two copies of a local raise none.
#[test]
fn test_own_value_two_aliases_of_a_parameter_raise_a_count_each() {
    assert_eq!(
        raises_in_with_a_handle("let b = a; let c = a; return b.n + c.n;"),
        2
    );
    assert_eq!(
        raises_in("let a = share new Tag(n); let b = a; let c = a; return b.n + c.n;"),
        0
    );
}

/// Two fresh objects each own their count already; a copy of a parameter raises one.
#[test]
fn test_own_value_fresh_counted_objects_raise_none() {
    assert_eq!(
        raises_in("let a = share new Tag(n); let b = share new Tag(n); return a.n + b.n;"),
        0
    );
    assert_eq!(raises_in_with_a_handle("let b = a; return b.n;"), 1);
}

/// An assignment that copies a parameter raises the count it stores.
#[test]
fn test_own_value_assigned_alias_raises_one_count() {
    assert_eq!(
        raises_in_with_a_handle("var b = share new Tag(1); b = a; return b.n;"),
        1
    );
}

/// An assignment of a fresh object stores a count that is already owned; the copy does not.
#[test]
fn test_own_value_reassigned_fresh_value_raises_none() {
    assert_eq!(
        raises_in("var b = share new Tag(1); b = share new Tag(2); return b.n;"),
        0
    );
    assert_eq!(
        raises_in_with_a_handle("var b = share new Tag(1); b = a; return b.n;"),
        1
    );
}

/// Only the path that copies a parameter raises a count; the fresh path owns its own.
#[test]
fn test_own_value_choice_raises_on_the_path_that_aliases() {
    assert_eq!(
        raises_in("let a = share new Tag(n); let b = n > 1 ? a : share new Tag(2); return b.n;"),
        1
    );
}

/// A choice between two names raises a count on each path.
#[test]
fn test_own_value_choice_of_two_names_raises_on_each_path() {
    assert_eq!(
        raises_in("let a = share new Tag(n); let c = share new Tag(3); let b = n > 1 ? a : c; return b.n;"),
        2
    );
}

/// A choice between two fresh objects raises nothing, while the choice that copies a name
/// raises on its aliasing path.
#[test]
fn test_own_value_choice_of_fresh_objects_raises_none() {
    assert_eq!(
        raises_in("let a = share new Tag(n); let b = n > 1 ? share new Tag(1) : share new Tag(2); return a.n + b.n;"),
        0
    );
    assert_eq!(
        raises_in("let a = share new Tag(n); let b = n > 1 ? a : share new Tag(2); return b.n;"),
        1
    );
}
