//! What a launch does with the objects it is handed, counted end to end.
//!
//! A thread or a task outlives the call that launched it, so the object it reads
//! is kept alive by a count (`Shared<T>`) or handed over (`own`) — a borrowed
//! object cannot be launched at all, which the `compile_fail` corpus holds. Each
//! program counts its `drop()` calls through the shared log and is held to as
//! many releases as allocations, so an `own` object the frame withholds and the
//! worker never releases is a missing drop, and one both release is a second
//! one.
//!
//! The launches join or await before the scenario returns, except the replaced
//! pool, which settles on the count itself: its workers outlive the pool that
//! started them by design.

use axle_codegen::OptLevel;

use super::alloc_stats::{build_source_and_run_at, AllocCounter};
use super::drop_support::assert_drop_count;

/// An `own` object the launching function hands to a thread is released by the
/// worker, once, when the entry returns.
#[test]
fn test_own_object_launched_on_a_thread_is_released_once() {
    assert_drop_count(
        "own_object_launched_on_a_thread_is_released_once",
        1,
        r#"
use std::concurrent::Thread;
use std::lang::IllegalStateException;

fn work(n : Node) : void { let v : i32 = n.v; }
fn launch(own n : Node) : Thread ! IllegalStateException { return Thread::run(work, n); }
fn scenario(log : Shared<Log>) : void {
    try {
        let t : Thread = launch(new Node(1, log));
        t.join();
    } catch e : IllegalStateException {}
}
"#,
    );
}

/// The same hand-over to a task: the task is the object's only owner.
#[test]
fn test_own_object_launched_on_a_task_is_released_once() {
    assert_drop_count(
        "own_object_launched_on_a_task_is_released_once",
        1,
        r#"
fn read(n : Node) : i32 { return n.v; }
fn launch(own n : Node) : Future<i32> { return spawn read(n); }
fn scenario(log : Shared<Log>) : void {
    let f : Future<i32> = launch(new Node(1, log));
    let got : i32 = await f;
}
"#,
    );
}

/// A `dyn Trait` value cannot be released by naming its class: the worker
/// dispatches on the object's type tag, as the frame's scope exit would.
#[test]
fn test_own_trait_value_launched_on_a_thread_is_released_once() {
    assert_drop_count(
        "own_trait_value_launched_on_a_thread_is_released_once",
        1,
        r#"
use std::concurrent::Thread;
use std::lang::IllegalStateException;

trait Job { fn spin(self) : void; }

class Counted : Job {
    log : Shared<Log>;
    constructor(log : Shared<Log>) { self.log = log; }
    pub fn spin(self) : void { let n : i32 = self.log.n; }
    drop() { self.log.n = self.log.n + 1; }
}

fn work(job : Job) : void { job.spin(); }
fn launch(own job : Job) : Thread ! IllegalStateException { return Thread::run(work, job); }
fn scenario(log : Shared<Log>) : void {
    try {
        let job : Counted = new Counted(log);
        let t : Thread = launch(job);
        t.join();
    } catch e : IllegalStateException {}
}
"#,
    );
}

/// A buffer is released by its element walk and its free, in the worker.
#[test]
fn test_own_array_launched_on_a_thread_is_released() {
    assert_drop_count(
        "own_array_launched_on_a_thread_is_released",
        0,
        r#"
use std::concurrent::Thread;
use std::lang::IllegalStateException;

fn work(xs : i64[]) : void { let v : i64 = xs[0]; }
fn launch(own xs : i64[]) : Thread ! IllegalStateException { return Thread::run(work, xs); }
fn scenario(log : Shared<Log>) : void {
    try {
        let mut xs : i64[] = new i64[8];
        xs[0] = 3;
        let t : Thread = launch(xs);
        t.join();
    } catch e : IllegalStateException {}
}
"#,
    );
}

/// Two launches, two objects: each worker releases its own, once. Joined in
/// turn, so the two drops never race on the shared log.
#[test]
fn test_two_own_objects_launched_on_two_threads_are_released_twice() {
    assert_drop_count(
        "two_own_objects_launched_on_two_threads_are_released_twice",
        2,
        r#"
use std::concurrent::Thread;
use std::lang::IllegalStateException;

fn work(n : Node) : void { let v : i32 = n.v; }
fn launch(own n : Node) : Thread ! IllegalStateException { return Thread::run(work, n); }
fn scenario(log : Shared<Log>) : void {
    try {
        let a : Thread = launch(new Node(1, log));
        a.join();
        let b : Thread = launch(new Node(2, log));
        b.join();
    } catch e : IllegalStateException {}
}
"#,
    );
}

/// A thread prepared with `Thread::create` and started by `run()` hands over
/// exactly as `Thread::run` does.
#[test]
fn test_own_object_on_a_created_thread_is_released_once_after_run() {
    assert_drop_count(
        "own_object_on_a_created_thread_is_released_once_after_run",
        1,
        r#"
use std::concurrent::Thread;
use std::lang::IllegalStateException;

fn work(n : Node) : void { let v : i32 = n.v; }
fn prepare(own n : Node) : Thread { return Thread::create(work, n); }
fn scenario(log : Shared<Log>) : void {
    try {
        let t : Thread = prepare(new Node(1, log));
        t.run();
        t.join();
    } catch e : IllegalStateException {}
}
"#,
    );
}

/// A `Shared<T>` crosses by count: two workers and the frame each hold one, and
/// the last to let go releases the object, once.
#[test]
fn test_shared_object_launched_on_two_threads_is_released_once() {
    assert_drop_count(
        "shared_object_launched_on_two_threads_is_released_once",
        1,
        r#"
use std::concurrent::Thread;
use std::lang::IllegalStateException;

fn work(n : Shared<Node>) : void { let v : i32 = n.v; }
fn scenario(log : Shared<Log>) : void {
    try {
        let s : Shared<Node> = share new Node(1, log);
        let a : Thread = Thread::run(work, s);
        let b : Thread = Thread::run(work, s);
        a.join();
        b.join();
    } catch e : IllegalStateException {}
}
"#,
    );
}

/// The same count crossing into tasks.
#[test]
fn test_shared_object_launched_on_two_tasks_is_released_once() {
    assert_drop_count(
        "shared_object_launched_on_two_tasks_is_released_once",
        1,
        r#"
fn read(n : Shared<Node>) : i32 { return n.v; }
fn scenario(log : Shared<Log>) : void {
    let s : Shared<Node> = share new Node(1, log);
    let a : Future<i32> = spawn read(s);
    let b : Future<i32> = spawn read(s);
    let x : i32 = await a;
    let y : i32 = await b;
}
"#,
    );
}

/// A pool that launches two workers on its gate and is overwritten without a
/// shutdown.
/// The gate is a `Shared<T>`, so each worker's count keeps it alive past the
/// pool that started it, and it is released exactly once when the last worker
/// lets go. The scenario runs the replacement five rounds of thirty, and waits
/// on the drop count — the workers outlive the scenario's own loop — before it
/// asks for the balance.
#[test]
fn test_replaced_pool_with_shared_gates_is_balanced_and_stable() {
    let scenario = format!(
        "const ROUNDS : i32 = {ROUNDS};
const GATES_PER_ROUND : i32 = {GATES_PER_ROUND};
{REPLACED_POOL}"
    );
    assert_drop_count(
        "replaced_pool_with_shared_gates_is_balanced_and_stable",
        ROUNDS * GATES_PER_ROUND,
        &scenario,
    );
}

/// Rounds of pool replacement in one run.
const ROUNDS: i32 = 5;

/// Gates one round releases: the thirty replacements and the pool built first.
const GATES_PER_ROUND: i32 = 31;

const REPLACED_POOL: &str = r#"
use std::concurrent::Thread;
use std::lang::IllegalStateException;
use std::sys::sleep;

// Counts its release under the log's own lock: the workers release gates from
// several threads at once, and a plain increment would lose some.
class Gate {
    pub v : i32 = 1;
    log : Shared<Log>;

    constructor(log : Shared<Log>) { self.log = log; }

    drop() {
        synchronized (self.log) {
            self.log.n = self.log.n + 1;
        }
    }
}

fn worker(gate : Shared<Gate>) : void { let v : i32 = gate.v; }

class Pool {
    gate : Shared<Gate>;

    constructor(log : Shared<Log>) {
        self.gate = share new Gate(log);
        try {
            Thread::run(worker, self.gate);
            Thread::run(worker, self.gate);
        } catch e : IllegalStateException {}
    }
}

class Holder {
    pub pool : Pool;

    constructor(log : Shared<Log>) { self.pool = new Pool(log); }

    pub fn resume(mut self, log : Shared<Log>) : void { self.pool = new Pool(log); }
}

fn scenario(log : Shared<Log>) : void {
    for (round of 0..ROUNDS) {
        let mut h : Holder = new Holder(log);
        for (i of 0..30) { h.resume(log); }
    }
    for (spin of 0..4000) {
        let mut seen : i32 = 0;
        synchronized (log) { seen = log.n; }
        if (seen >= ROUNDS * GATES_PER_ROUND) { break; }
        sleep(1);
    }
    sleep(100);
}
"#;

/// An `own` parameter the function reads again after the launch is not handed
/// over: the worker releasing it while the frame still reads it would be a use
/// after free, and both releasing it a second release. The frame withholds its
/// release for every launch, so the object leaks instead; the program must
/// finish and never count more than one drop.
#[test]
fn test_own_param_used_after_the_launch_is_never_released_twice() {
    let source = r#"
class Log { pub n : i32 = 0; }

class Node {
    pub v : i32;
    log : Shared<Log>;
    constructor(v : i32, log : Shared<Log>) { self.v = v; self.log = log; }
    drop() { self.log.n = self.log.n + 1; }
}

fn read(n : Node) : i32 { return n.v; }

fn launch(own n : Node) : i32 {
    let f : Future<i32> = spawn read(n);
    let got : i32 = await f;
    return got + n.v;
}

fn main() : i32 {
    let log : Shared<Log> = share new Log();
    let total : i32 = launch(new Node(1, log));
    if (total != 2) { return 1; }
    if (log.n > 1) { return 2; }
    return 0;
}
"#;
    for opt_level in [OptLevel::O0, OptLevel::O2] {
        let tag = "own_param_used_after_the_launch";
        let (code, stderr) =
            build_source_and_run_at(source, AllocCounter::Uncounted, tag, opt_level);
        assert_eq!(
            code,
            Some(0),
            "{tag}: the object was released twice, or the launch broke the read\n{stderr}"
        );
    }
}
