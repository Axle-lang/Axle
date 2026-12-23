//! What a choice that waits becomes: every shape in every position, alone and
//! inside another, must leave no wait on the stack that resumes the machine.

use axle_hir_core::naming::machine_clone_name;
use axle_hir_core::verdict::SpawnRuntime;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::HirProgram;
use axle_hir::stmt::HirBlock;
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, HirVisit};

use crate::tests::{analyze_code, user_fn};

const PRELUDE: &str = "use runtime::lang::Exception;\n\
    enum Got { Some(i32), Pair(i32, i32), None }\n\
    fn tick(n : i32) : i32 { sleep(1); return n; }\n\
    fn add(a : i32, b : i32) : i32 { return a + b; }\n\
    fn maybe(n : i32) : i32 | null { if (n > 5) { return n; } return null; }\n\
    fn got(n : i32) : Got { if (n > 5) { return Got::Some(n); } return Got::Pair(n, 1); }\n";

/// Each shape that yields an `i32` and waits for `W` on some path.
const SHAPES: [&str; 11] = [
    "(n > 0 ? W : 0)",
    "(n > 0 ? 0 : W)",
    "(n > 0 && W > 0 ? 1 : 2)",
    "(n > 0 || W > 0 ? 1 : 2)",
    "(maybe(n) ?? W)",
    "(match n { 1 => W, 2 => 7, _ => 0 })",
    "(match n { k if k > 3 => k + W, _ => W })",
    "(match got(n) { Got::Some(a) => a + W, Got::Pair(a, b) => W + a * b, Got::None => 0 })",
    "(match n { 1 => { return W; }, _ => 0 })",
    "add(n, W)",
    "(match W { 1 => 4, _ => W })",
];

/// Each place a value `V` is wanted in a body that returns an `i32`.
const POSITIONS: [&str; 10] = [
    "return V;",
    "let r : i32 = V; return r;",
    "var r : i32 = n; r = V; return r + n;",
    "V; return n;",
    "if (V > 0) { return 1; } return 0;",
    "var i : i32 = 0; while (i < V) { i = i + 1; } return i;",
    "var s : i32 = 0; for (i of 0..n) { s = s + V; } return s;",
    "try { return V; } catch e : Exception { return 9; }",
    "return add(add(n, V), V);",
    "for (i of 0..n) { match i { 1 => { break; }, 2 => { continue; }, _ => { V; } } } return n;",
];

/// The bodies of `bodies` whose launch keeps a stack, each compiled as the body
/// of a function of its own.
fn keeping_a_stack(bodies: &[String]) -> Vec<&String> {
    let probes = (0..).zip(bodies);
    let mut source = String::from(PRELUDE);
    for (at, body) in probes.clone() {
        source += &format!("fn probe{at}(n : i32) : i32 {{ {body} }}\n");
    }
    source += "fn main() : i32 { var s : i32 = 0;\n";
    for (at, _) in probes.clone() {
        source += &format!("s = s + await spawn probe{at}(1);\n");
    }
    source += "return s; }\n";

    let program = match analyze_code(&source) {
        Ok(program) => program,
        Err(errors) => panic!("the fixture compiles: {errors:?}\n{source}"),
    };
    let stackless = launched_without_a_stack(&program);
    probes
        .filter(|(at, _)| !stackless.contains(&machine_clone_name(&format!("probe{at}"))))
        .map(|(_, body)| body)
        .collect()
}

/// The machines `main` launches on no stack.
fn launched_without_a_stack(program: &HirProgram) -> Vec<String> {
    struct Launches<'a> {
        program: &'a HirProgram,
        stackless: Vec<String>,
    }
    impl HirVisit for Launches<'_> {
        fn visit_expr(&mut self, expr: &HirExpr) {
            if let HirExprKind::Spawn(spawn) = &expr.kind {
                if let HirExprKind::CoroCreate(create) = &spawn.call.kind {
                    if spawn.runtime == SpawnRuntime::Coroutine {
                        let machine = self.program.function(create.resume);
                        self.stackless.push(machine.name.clone());
                    }
                }
            }
            walk_hir_expr(self, expr);
        }
    }
    let mut launches = Launches {
        program,
        stackless: Vec::new(),
    };
    let main: &HirBlock = &user_fn(program, "main").body;
    walk_hir_block(&mut launches, main);
    launches.stackless
}

fn assert_all_are_cut(bodies: &[String]) {
    let kept = keeping_a_stack(bodies);
    assert!(kept.is_empty(), "{} keep a stack: {kept:#?}", kept.len());
}

#[test]
fn test_waiting_choices_every_shape_is_cut_in_every_position() {
    let mut bodies = Vec::new();
    for position in POSITIONS {
        for shape in SHAPES {
            bodies.push(position.replace('V', &shape.replace('W', "tick(n)")));
        }
    }
    assert_all_are_cut(&bodies);
}

#[test]
fn test_waiting_choices_every_shape_is_cut_inside_every_other() {
    let mut bodies = Vec::new();
    for outer in SHAPES {
        for inner in SHAPES {
            let inner = inner.replace('W', "tick(n)");
            bodies.push(format!("return {};", outer.replace('W', &inner)));
        }
    }
    assert_all_are_cut(&bodies);
}

/// The value may be anything a slot can hold, and a branch may leave instead of
/// yielding one.
#[test]
fn test_waiting_choices_is_cut_whatever_it_yields() {
    let bodies = [
        "let s : string = n > 0 ? \"a${tick(n)}\" : \"none\"; return s.length as i32;",
        "let w : i64 = n > 0 ? tick(n) as i64 : 3; return w as i32;",
        "let m : i32 | null = maybe(n) ?? tick(n); return m ?? 4;",
        "let m : i32 | null = n > 0 ? maybe(tick(n)) : maybe(2); return m ?? tick(2);",
        "let r : i32 = match n { 1 => tick(n), _ => { return 8; } }; return r;",
        "let r : i32 = match n { 1 => { return tick(n); }, _ => 3 }; return r;",
        "match n { 1 => { sleep(1); }, _ => {} } return n;",
        "match n { 1 => { for (i of 0..3) { tick(i); } }, _ => {} } return n;",
        "match n { 1 => { while (tick(n) > 5) { } }, _ => { tick(2); } } return n;",
    ]
    .map(String::from);
    assert_all_are_cut(&bodies);
}

/// A guard runs while the arm is being picked, where nothing can be cut.
#[test]
fn test_waiting_choices_a_guard_that_waits_keeps_its_stack() {
    let guarded = [String::from(
        "return match n { k if tick(k) > 0 => tick(k), _ => 0 };",
    )];
    assert_eq!(keeping_a_stack(&guarded).len(), 1);
}
