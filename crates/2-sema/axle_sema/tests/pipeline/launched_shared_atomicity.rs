//! A `Shared<T>` handed to a task is counted atomically, whether the task keeps
//! a stack or runs as a machine: both run on whichever carrier takes them.

use axle_hir::program::HirProgram;

use super::analyze_code;

const DECLARATIONS: &str = "
class Counter {
    pub hits : i32;
    constructor() { self.hits = 0; }
}
class Holder {
    c : Shared<Counter>;
    constructor(c : Shared<Counter>) { self.c = c; }
}
";

/// Whether the analysis proved `Counter` never leaves the thread that made it.
fn counter_is_confined(program: &HirProgram) -> bool {
    program
        .thread_local_shared_classes
        .iter()
        .any(|class| program.class_name(*class).as_deref() == Some("Counter"))
}

fn analysed(body: &str) -> HirProgram {
    analyze_code(&format!("{DECLARATIONS}{body}")).expect("the fixture compiles")
}

#[test]
fn test_thread_locality_shared_argument_of_a_machine_is_atomic() {
    let program = analysed(
        "fn make(c : Shared<Counter>) : Holder { sleep(1); return new Holder(c); }
fn main() : i32 {
    let c : Shared<Counter> = share new Counter();
    let made : Holder = await spawn make(c);
    return c.hits;
}",
    );
    assert!(!counter_is_confined(&program));
}

/// The task makes the object itself, so only what it returns names the class.
#[test]
fn test_thread_locality_shared_result_of_a_machine_is_atomic() {
    let program = analysed(
        "fn make() : Holder { sleep(1); return new Holder(share new Counter()); }
fn main() : i32 {
    let made : Holder = await spawn make();
    return 0;
}",
    );
    assert!(!counter_is_confined(&program));
}

#[test]
fn test_thread_locality_shared_no_task_reaches_is_confined() {
    let program = analysed(
        "fn main() : i32 {
    let c : Shared<Counter> = share new Counter();
    let held : Holder = new Holder(c);
    return c.hits;
}",
    );
    assert!(counter_is_confined(&program));
}
