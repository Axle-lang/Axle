//! `HirBlock::bound_locals` read off programs the real front end produced:
//! every binder form a body can hold, each one named.

use axle_hir::program::HirProgram;

use super::analyze_code;

/// The names of the locals `function`'s body binds, sorted.
fn bound_names(program: &HirProgram, function: &str) -> Vec<String> {
    let f = program
        .functions
        .iter()
        .find(|f| f.name == function)
        .expect("the fixture declares the function");
    let bound = f.body.locals_bound_within();
    let mut names: Vec<String> = f
        .locals
        .iter()
        .filter(|local| bound.contains(&local.id))
        .map(|local| local.name.clone())
        .collect();
    names.sort();
    names
}

/// A `let`, a `for-of` pattern, a `match` arm's binder and a `catch` clause's
/// variable are each bound by the body; a parameter is not.
#[test]
fn test_bound_locals_every_binder_form_is_named() {
    let source = "exception Boom {
    constructor(message : string) { super(message); }
}
enum Shape {
    Circle(i64),
    Dot,
}
@inline(never)
fn risky(n : i64) : i64 ! Boom {
    if (n > 3) { throw Boom(\"big\"); }
    return n;
}
fn walk(xs : i64[], s : Shape) : i64 {
    var total : i64 = 0;
    for (x of xs) { total = total + x; }
    let r : i64 = match s {
        Shape::Circle(radius) => radius,
        Shape::Dot => 0,
    };
    try {
        total = total + risky(r);
    } catch e : Boom {
        total = total - 1;
    }
    return total;
}
fn main() : i32 { return 0; }
";
    let program = analyze_code(source).expect("the fixture compiles");
    let names = bound_names(&program, "walk");
    for expected in ["e", "r", "radius", "total", "x"] {
        assert!(
            names.contains(&expected.to_string()),
            "`{expected}` is bound by the body, got {names:?}"
        );
    }
}
