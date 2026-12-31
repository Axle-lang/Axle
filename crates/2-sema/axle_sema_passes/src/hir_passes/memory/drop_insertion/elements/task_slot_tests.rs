//! The tasks an array holds, off real front-end output: a task nobody awaited is given up
//! with the array, or by the store that writes over it, and never while something else can
//! still await it.

use axle_hir_core::verdict::ArrayElementCleanup;

use axle_hir::stmt::HirStmtKind;

use crate::tests;

const TASKS: &str = "use std::lang::TimeoutException;
class Node { pub v : i32; Node(v : i32) { self.v = v; } drop() { print(\"d\"); } }
struct Named { task : Future<Node>; }
class Kept { pub task : Future<Node>; Kept(task : Future<Node>) { self.task = task; } }
class Pool { pub tasks : Future<Node>[]; Pool(n : i32) { self.tasks = new Future<Node>[n]; } }
fn work(n : i32) : Node { return new Node(n); }
fn one(f : Future<Node>) : i32 { let a = await f; return a.v; }
fn picked(fs : Future<Node>[]) : Future<Node> { return fs[0]; }
fn moved(from : Future<Node>[], mut to : Future<Node>[]) { to[0] = from[0]; }
fn launched(n : i32) : Future<Node>[] {
    let fs = new Future<Node>[n];
    for (i of 0..n) { fs[i] = spawn work(i); }
    return fs;
}
";

/// Two tasks in an array whose length only the running program knows.
const PAIR: &str = "let fs : Future<Node>[] = [spawn work(1), spawn work(2)];";

/// The releases of a function that give tasks up.
#[derive(Debug, PartialEq, Eq)]
struct GivenUp {
    /// Arrays released with every task they still hold.
    arrays: usize,
    /// Single slots emptied of their task.
    slots: usize,
}

impl GivenUp {
    /// The releases of `job`, declared as `signature` and running `body`.
    fn by(signature: &str, body: &str) -> Self {
        let program = tests::analyze_code_uninlined(&format!(
            "{TASKS}fn job{signature} {{ {body} }}\nfn main() : i32 {{ return 0; }}"
        ));
        Self {
            arrays: tests::count_stmts(&program, "job", |kind| {
                matches!(
                    kind,
                    HirStmtKind::FreeArray {
                        element_cleanup: ArrayElementCleanup::CancelTask,
                        ..
                    }
                )
            }),
            slots: tests::count_stmts(&program, "job", |kind| {
                matches!(
                    kind,
                    HirStmtKind::ReclaimSlot {
                        cleanup: ArrayElementCleanup::CancelTask,
                        ..
                    }
                )
            }),
        }
    }
}

/// Waiting on a slot asks its task, and leaves the others to the array.
#[test]
fn test_task_slots_an_array_only_waited_on_gives_its_tasks_up() {
    let bodies = [
        "return 0;",
        "let a = await fs[0]; return a.v;",
        "let a = await fs[0]; let b = await fs[1]; return a.v + b.v;",
        "return fs[0].isAlive() ? 1 : 0;",
        "try { let a = await fs[c ? 0 : 1].timeout(5); return a.v; } catch e : TimeoutException { return 9; }",
        "var s = 0; for (f of fs) { let a = await f; s = s + a.v; if (s > 0) { break; } } return s;",
        "defer { let a = await fs[0]; } return 0;",
    ];
    for body in bodies {
        let given_up = GivenUp::by("(c : bool) : i32", &format!("{PAIR} {body}"));
        assert!(given_up.arrays >= 1, "{body}: {given_up:?}");
        assert_eq!(given_up.slots, 0, "{body}");
    }
}

/// The caller of `launched` receives its tasks with the array.
#[test]
fn test_task_slots_an_array_a_function_filled_gives_its_tasks_up() {
    let body = "let fs = launched(3); let a = await fs[0]; return a.v;";
    assert_eq!(
        GivenUp::by("() : i32", body),
        GivenUp {
            arrays: 1,
            slots: 0
        }
    );
}

/// An array of a known length lies in the frame: each slot is emptied on its own.
#[test]
fn test_task_slots_an_array_in_the_frame_gives_up_each_slot() {
    let body = "let fs = [spawn work(1), spawn work(2)]; let a = await fs[0]; return a.v;";
    assert_eq!(
        GivenUp::by("() : i32", body),
        GivenUp {
            arrays: 0,
            slots: 2
        }
    );
}

/// The store writes over the only number of the task the slot held.
#[test]
fn test_task_slots_a_launch_over_a_task_gives_up_the_one_it_replaces() {
    let bodies = [
        "fs[0] = spawn work(3); return 0;",
        "fs[0] = spawn work(3); let a = await fs[0]; return a.v;",
        "let a = await fs[0]; fs[0] = spawn work(3); return a.v;",
        "for (i of 0..4) { fs[1] = spawn work(i); } return 0;",
    ];
    for body in bodies {
        assert_eq!(
            GivenUp::by("() : i32", &format!("{PAIR} {body}")),
            GivenUp {
                arrays: 1,
                slots: 1
            },
            "{body}"
        );
    }
}

/// A task that leaves through any of these is awaited later by whoever received it.
#[test]
fn test_task_slots_a_task_somebody_else_may_await_is_left_alone() {
    let departures = [
        ("(c : bool) : Future<Node>", "return c ? fs[0] : fs[1];"),
        ("() : Future<Node>", "return fs[0];"),
        ("() : Future<Node>", "let f = fs[0]; return f;"),
        (
            "() : Future<Node>",
            "for (f of fs) { return f; } return fs[1];",
        ),
        ("() : Future<Node>", "return picked(fs);"),
        ("() : Future<Node>", "let f = picked(fs); return f;"),
        ("() : (Future<Node>, i32)", "return (fs[0], 1);"),
        ("() : Named", "return Named { task: fs[0] };"),
        ("() : Kept", "return new Kept(fs[0]);"),
        ("() : Future<Node>[]", "return [...fs];"),
        (
            "() : Future<Node>[]",
            "let gs = new Future<Node>[2]; gs[0] = fs[0]; return gs;",
        ),
        ("() : Future<Node>[][]", "return [fs];"),
        ("() : i32", "return one(fs[0]);"),
        (
            "(mut to : Future<Node>[]) : i32",
            "moved(fs, mut to); return 0;",
        ),
        (
            "(mut to : Future<Node>[]) : i32",
            "to[0] = fs[0]; return 0;",
        ),
        (
            "(mut pool : Pool) : i32",
            "pool.tasks[0] = fs[0]; return 0;",
        ),
    ];
    for (signature, body) in departures {
        assert_eq!(
            GivenUp::by(signature, &format!("{PAIR} {body}")),
            GivenUp {
                arrays: 0,
                slots: 0
            },
            "{body}"
        );
    }
}

/// The array itself goes to the caller, who releases it.
#[test]
fn test_task_slots_an_array_handed_back_is_left_to_its_caller() {
    for body in ["return fs;", "let gs = fs; return gs;"] {
        assert_eq!(
            GivenUp::by("() : Future<Node>[]", &format!("{PAIR} {body}")),
            GivenUp {
                arrays: 0,
                slots: 0
            },
            "{body}"
        );
    }
}

/// `x` still names the task the store writes over.
#[test]
fn test_task_slots_a_store_over_a_task_that_kept_a_name_empties_no_slot() {
    let body = "let x = fs[0]; fs[0] = spawn work(3); let a = await x; return a.v;";
    let given_up = GivenUp::by("() : i32", &format!("{PAIR} {body}"));
    assert_eq!(given_up.slots, 0);
}
