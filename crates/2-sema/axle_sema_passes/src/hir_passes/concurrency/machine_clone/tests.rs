//! The machine clone, read back from the whole pipeline: which spawned
//! functions gain a machine clone, that the spawn runs it, and that the
//! natural body stays a plain function.

use axle_hir_core::naming;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::query::Probe;
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, HirVisit};

use crate::tests::analyze_code;

const NAP: &str = "fn nap(ms : i64) : i32 { sleep(ms); return 1; }";

fn lowered(source: &str) -> HirProgram {
    analyze_code(source).expect("the fixture compiles")
}

fn function<'p>(program: &'p HirProgram, name: &str) -> Option<&'p HirFunction> {
    program.functions.iter().find(|f| f.name == name)
}

/// Whether some `spawn` in `program` runs the coroutine the function `name` resumes.
fn spawns_a_coroutine_of(program: &HirProgram, name: &str) -> bool {
    struct Spawns<'p> {
        program: &'p HirProgram,
        name: &'p str,
        found: bool,
    }
    impl HirVisit for Spawns<'_> {
        fn visit_expr(&mut self, expr: &HirExpr) {
            if let HirExprKind::Spawn(spawn) = &expr.kind {
                if let HirExprKind::CoroCreate(cc) = &spawn.call.kind {
                    let resume = self.program.try_function(cc.resume);
                    self.found |= resume.is_some_and(|f| f.name == self.name);
                }
            }
            walk_hir_expr(self, expr);
        }
    }
    let mut walk = Spawns {
        program,
        name,
        found: false,
    };
    for f in &program.functions {
        walk_hir_block(&mut walk, &f.body);
    }
    walk.found
}

#[test]
fn test_machine_clone_spawned_sleeper_runs_its_machine_clone() {
    let program = lowered(&format!(
        "{NAP}\nfn main() : i32 {{ let f : Future<i32> = spawn nap(1); return await f + nap(0); }}"
    ));
    let clone_name = naming::machine_clone_name("nap");
    let clone = function(&program, &clone_name).expect("the spawned sleeper has a clone");
    assert!(clone.is_machine(), "the clone is a machine");
    let natural = function(&program, "nap").expect("the natural body stays");
    assert!(
        !natural.is_machine(),
        "the natural body stays a plain function"
    );
    let awaits = natural
        .body
        .any_expr(|expr| Probe::found_when(matches!(expr.kind, HirExprKind::Await(_))));
    assert!(!awaits, "the natural body keeps its plain `sleep`");
    assert!(
        spawns_a_coroutine_of(&program, &clone_name),
        "the spawn runs the clone's coroutine"
    );
}

#[test]
fn test_machine_clone_function_never_spawned_has_no_clone() {
    let program = lowered(&format!("{NAP}\nfn main() : i32 {{ return nap(1); }}"));
    assert!(function(&program, &naming::machine_clone_name("nap")).is_none());
}

#[test]
fn test_machine_clone_sleep_inside_a_for_of_has_a_clone() {
    let program = lowered(
        "fn naps(n : i32) : i32 { for (i of 0..n) { sleep(1); } return n; }\n\
         fn main() : i32 { let f : Future<i32> = spawn naps(2); return await f; }",
    );
    assert!(function(&program, &naming::machine_clone_name("naps")).is_some());
}

#[test]
fn test_machine_clone_sleep_inside_a_while_has_a_clone() {
    let program = lowered(
        "fn naps(n : i32) : i32 { var i : i32 = 0; while (i < n) { sleep(1); i = i + 1; } return i; }\n\
         fn main() : i32 { let f : Future<i32> = spawn naps(2); return await f; }",
    );
    assert!(function(&program, &naming::machine_clone_name("naps")).is_some());
}

#[test]
fn test_machine_clone_wait_inside_a_defer_has_no_clone() {
    let program = lowered(&format!(
        "{NAP}\nfn tidies() : i32 {{ defer nap(1); return 2; }}\n\
         fn main() : i32 {{ let f : Future<i32> = spawn tidies(); return await f; }}"
    ));
    assert!(function(&program, &naming::machine_clone_name("tidies")).is_none());
}

#[test]
fn test_machine_clone_callee_of_a_clone_is_cloned_and_awaited() {
    let program = lowered(&format!(
        "{NAP}\nfn twice(ms : i64) : i32 {{ return nap(ms) + nap(ms); }}\n\
         fn main() : i32 {{ let f : Future<i32> = spawn twice(1); return await f; }}"
    ));
    assert!(function(&program, &naming::machine_clone_name("twice")).is_some());
    assert!(
        function(&program, &naming::machine_clone_name("nap")).is_some(),
        "the clone awaits its callee's own clone"
    );
}

/// A destructor that waits, and a function that releases nothing of its class.
const WAITING_DESTRUCTOR: &str = "class Slow { constructor() {} drop() { sleep(1); } }\n\
    class Holder { pub held : Slow; constructor() { self.held = new Slow(); } }";

/// `source` beside [`NAP`] and [`WAITING_DESTRUCTOR`], and whether `name` has a clone.
fn has_a_clone_beside_a_waiting_destructor(source: &str, name: &str) -> bool {
    let program = lowered(&format!("{NAP}\n{WAITING_DESTRUCTOR}\n{source}"));
    function(&program, &naming::machine_clone_name(name)).is_some()
}

#[test]
fn test_machine_clone_unrelated_waiting_destructor_costs_no_clone() {
    assert!(has_a_clone_beside_a_waiting_destructor(
        "fn unrelated() : void { let s : Slow = new Slow(); }\n\
         fn main() : i32 { unrelated(); let f : Future<i32> = spawn nap(1); return await f; }",
        "nap",
    ));
}

#[test]
fn test_machine_clone_body_that_releases_a_waiting_object_has_no_clone() {
    for owned in ["Slow", "Holder"] {
        let source = format!(
            "fn owns() : i32 {{ let o : {owned} = new {owned}(); return nap(1); }}\n\
             fn main() : i32 {{ let f : Future<i32> = spawn owns(); return await f; }}"
        );
        assert!(
            !has_a_clone_beside_a_waiting_destructor(&source, "owns"),
            "releasing a `{owned}` waits"
        );
    }
}

#[test]
fn test_machine_clone_callee_that_releases_a_waiting_object_has_no_clone() {
    assert!(!has_a_clone_beside_a_waiting_destructor(
        "fn releases() : void { let s : Slow = new Slow(); }\n\
         fn calls() : i32 { releases(); return nap(1); }\n\
         fn main() : i32 { let f : Future<i32> = spawn calls(); return await f; }",
        "calls",
    ));
}

/// A plain body may hold a capturing closure; a machine may not (E0734), so
/// its spawn keeps a stack instead of being refused.
#[test]
fn test_machine_clone_body_with_a_capturing_closure_has_no_clone() {
    let program = lowered(&format!(
        "{NAP}\nfn holds(k : i32) : i32 {{ let h : () => i32 = () => k; return nap(1) + k; }}\n\
         fn main() : i32 {{ let f : Future<i32> = spawn holds(1); return await f; }}"
    ));
    assert!(function(&program, &naming::machine_clone_name("holds")).is_none());
}

/// A class whose instance and static methods both wait.
const NAPPER: &str = "class Napper { pub n : i32; constructor() { self.n = 1; }\n\
    pub fn nap(self) : i32 { sleep(1); return self.n; }\n\
    pub static fn rest(n : i32) : i32 { sleep(1); return n; } }";

#[test]
fn test_machine_clone_spawned_method_runs_its_clone() {
    for (launch, method) in [("p.nap()", "nap"), ("Napper::rest(1)", "rest")] {
        let program = lowered(&format!(
            "{NAPPER}\nfn main() : i32 {{ let p : Napper = new Napper();\n\
             let f : Future<i32> = spawn {launch}; return await f; }}"
        ));
        let clone = program
            .functions
            .iter()
            .find(|f| f.name.ends_with(&naming::machine_clone_name(method)))
            .unwrap_or_else(|| panic!("`{method}` has no clone"));
        assert!(spawns_a_coroutine_of(&program, &clone.name));
    }
}

/// The awaiter reads the object through the result, so the task cannot release
/// the holder built in its launch: the program compiles, and nobody does.
#[test]
fn test_machine_clone_result_naming_a_fresh_argument_compiles() {
    let program = lowered(
        "class Node { pub v : i32; constructor(v : i32) { self.v = v; } }
class Holder { pub node : Node; constructor(own node : Node) { self.node = node; } }
fn view(h : Holder) : Node { sleep(1); return h.node; }
fn main() : i32 { let n : Node = await spawn view(new Holder(new Node(3))); return n.v; }",
    );
    assert!(spawns_a_coroutine_of(
        &program,
        &naming::machine_clone_name("view")
    ));
}
