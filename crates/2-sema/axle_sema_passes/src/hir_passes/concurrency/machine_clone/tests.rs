//! The machine clone, read back from the whole pipeline: which spawned
//! functions gain an `async` clone, that the spawn runs it, and that the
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
fn test_machine_clone_spawned_sleeper_runs_its_async_clone() {
    let program = lowered(&format!(
        "{NAP}\nfn main() : i32 {{ let f : Future<i32> = spawn nap(1); return await f + nap(0); }}"
    ));
    let clone_name = naming::machine_clone_name("nap");
    let clone = function(&program, &clone_name).expect("the spawned sleeper has a clone");
    assert!(clone.is_async, "the clone is an async fn");
    let natural = function(&program, "nap").expect("the natural body stays");
    assert!(!natural.is_async, "the natural body stays a plain function");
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
fn test_machine_clone_sleep_inside_a_loop_has_no_clone() {
    let program = lowered(
        "fn naps(n : i32) : i32 { var i : i32 = 0; while (i < n) { sleep(1); i = i + 1; } return i; }\n\
         fn main() : i32 { let f : Future<i32> = spawn naps(2); return await f; }",
    );
    assert!(function(&program, &naming::machine_clone_name("naps")).is_none());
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

/// A plain body may hold a capturing closure; an `async fn` may not (E0734), so
/// its spawn keeps a stack instead of being refused.
#[test]
fn test_machine_clone_body_with_a_capturing_closure_has_no_clone() {
    let program = lowered(&format!(
        "{NAP}\nfn holds(k : i32) : i32 {{ let h : () => i32 = () => k; return nap(1) + k; }}\n\
         fn main() : i32 {{ let f : Future<i32> = spawn holds(1); return await f; }}"
    ));
    assert!(function(&program, &naming::machine_clone_name("holds")).is_none());
}
