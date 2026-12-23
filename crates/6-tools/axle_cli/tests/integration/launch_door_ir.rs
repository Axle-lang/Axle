//! Which runtime entry a launch takes, and which door consumes the handle it
//! mints — read off the emitted IR.
//!
//! A stackful task, a coroutine and an OS thread all mint the same `i64` handle,
//! and the two thread doors have the same signature. A launch sent
//! through the wrong door still runs and a correct program still answers — the
//! backing a handle got is stated nowhere but the emitted call, and only the
//! backing decides which verb is legal on it (`await` on a task or a coroutine,
//! `join` on a thread). These tests are that statement.
//!
//! Read raw (`emit_ir_raw`): the property is which call codegen emitted, and
//! the optimiser may inline a thunk or fold a symbol away before `emit_ir` sees
//! it.

use super::support::{call_sites, function_body, raw_ir, spawn_thunk_body};

/// `spawn fn(...)` on a plain function.
const TASK: &str = "tests/samples/compile_pass/concurrency/spawn_await_basic.axle";
/// `Thread::run(f, args…)` — the thread starts at the launch.
const THREAD_RUN: &str = "tests/samples/compile_pass/concurrency/thread_two_bodies_one_atomic.axle";
/// `Thread::create(f, args…)` — the thread is prepared and started by `run()`.
const THREAD_CREATED: &str =
    "tests/samples/compile_pass/concurrency/thread_create_then_run_then_join.axle";
/// `spawn fn(...)` of one function that waits, its result an `i32`.
const SPAWN_WAITING: &str = "tests/samples/compile_pass/concurrency/spawn_waiting_worker.axle";
/// `spawn fn(...)` of plain functions the compiler runs as machines.
const SPAWN_PLAIN_MACHINE: &str = "tests/samples/compile_pass/concurrency/spawn_plain_machine.axle";
/// `spawn sleep(ms)`, a native the reactor's timers answer.
const SPAWN_SLEEP: &str = "tests/samples/compile_pass/concurrency/spawn_sleep_is_a_timer.axle";
/// `spawn fn(...)` of a function that waits inside a ternary arm.
const SPAWN_INLINE_WAIT: &str =
    "tests/samples/compile_pass/concurrency/spawn_of_a_ternary_wait_keeps_its_stack.axle";
/// A machine that spawns a function which never waits, and awaits it.
const MACHINE_AWAITS_A_TASK: &str =
    "tests/samples/compile_pass/concurrency/task_awaits_a_task.axle";

/// `spawn fn(…)` mints a stackful task, never an OS thread: only a task parks
/// its carrier, and only a task's value waits in a slot a `.timeout` may give
/// up on.
#[test]
fn test_a_plain_spawn_takes_the_task_door() {
    let ir = raw_ir(TASK);
    let main = function_body(&ir, "main");
    assert_eq!(
        call_sites(main, "@axle_task_spawn_releasing(").len(),
        1,
        "`spawn fn()` must launch on the task door:\n{main}"
    );
    assert!(
        call_sites(main, "@axle_thread_spawn(").is_empty()
            && call_sites(main, "@axle_thread_create(").is_empty(),
        "a `spawn` reached an OS-thread door:\n{main}"
    );
    // The absence above is not an empty body: the handle it minted is awaited.
    assert_eq!(
        call_sites(main, "@axle_await(").len(),
        1,
        "the sample must await the handle it launched:\n{main}"
    );
}

/// The task door takes the release of a value nobody consumes, the OS-thread
/// doors do not. A launch that swapped the two would still run — the argument
/// count differs by two, which is the whole reason the door is asserted here and
/// not in the exit code. Every door takes the reclaim of its block last.
#[test]
fn test_the_task_door_is_the_one_that_takes_a_release() {
    let ir = raw_ir(TASK);
    let main = function_body(&ir, "main");
    let launch = call_sites(main, "@axle_task_spawn_releasing(")
        .into_iter()
        .next()
        .expect("the sample launches a task");
    assert_eq!(
        launch.matches(',').count(),
        4,
        "the task door takes the entry, the argument block, the release pair and the reclaim:\n{launch}"
    );
}

/// `Thread::run(f, args…)` starts an OS thread at the launch.
#[test]
fn test_thread_run_starts_an_os_thread() {
    let ir = raw_ir(THREAD_RUN);
    assert_eq!(
        call_sites(&ir, "@axle_thread_spawn(").len(),
        2,
        "each `Thread::run` must reach the thread door:\n{ir}"
    );
    assert!(
        call_sites(&ir, "@axle_task_spawn_releasing(").is_empty(),
        "a `Thread::run` minted a stackful task:\n{ir}"
    );
    // The door is reached from the launching frames, not from a `declare`.
    let thunk = spawn_thunk_body(&ir);
    assert!(
        call_sites(thunk, "@axle_thread_spawn(").is_empty(),
        "the launch must sit in the launching frame:\n{thunk}"
    );
}

/// `Thread::create(f, args…)` prepares the thread without starting it: the
/// start is a later `run()` on the handle, and a create that reached the spawn
/// door would run the body before its caller asked for it.
#[test]
fn test_thread_create_prepares_without_starting() {
    let ir = raw_ir(THREAD_CREATED);
    let main = function_body(&ir, "main");
    assert_eq!(
        call_sites(main, "@axle_thread_create(").len(),
        1,
        "`Thread::create` must reach its own door:\n{main}"
    );
    assert!(
        call_sites(main, "@axle_thread_spawn(").is_empty(),
        "`Thread::create` started the thread it was asked to prepare:\n{main}"
    );
    // The start is the handle's `run()`, a stdlib call on the minted handle.
    assert_eq!(
        call_sites(main, "__axle_stdlib_concurrent_Thread_run(").len(),
        1,
        "the sample must start the prepared thread through `run()`:\n{main}"
    );
}

/// `spawn f(…)` of a machine that waits only where it was cut launches
/// the machine itself: a frame, no thunk and no task block. The body never runs
/// on the launching stack, so the call's own create-and-start must not appear.
#[test]
fn test_spawn_of_a_machine_launches_it_without_a_stack() {
    let ir = raw_ir(SPAWN_WAITING);
    let main = function_body(&ir, "main");
    let launches = call_sites(main, "@axle_coro_launch(");
    assert_eq!(
        launches.len(),
        1,
        "`spawn f()` must launch the machine:\n{main}"
    );
    assert!(
        call_sites(main, "@axle_task_spawn_releasing(").is_empty(),
        "the launch reserved a stack it does not need:\n{main}"
    );
    assert!(
        call_sites(main, "@axle_coro_create(").is_empty()
            && call_sites(main, "@axle_coro_start(").is_empty(),
        "the launcher ran the body itself:\n{main}"
    );
    // An `i32` is owed no release, so no argument block is packed for it.
    assert!(
        launches[0].contains("ptr null, ptr null)"),
        "a launch that hands nothing over packed a block:\n{}",
        launches[0]
    );
}

/// A plain function that waits through `sleep` launches the same way: the
/// source says `spawn f()` in both, and only the body decides.
#[test]
fn test_spawn_of_a_waiting_plain_function_launches_its_machine() {
    let ir = raw_ir(SPAWN_PLAIN_MACHINE);
    let main = function_body(&ir, "main");
    assert_eq!(
        call_sites(main, "@axle_coro_launch(").len(),
        3,
        "each spawned nap must launch its machine:\n{main}"
    );
    assert!(
        call_sites(main, "@axle_task_spawn_releasing(").is_empty(),
        "a spawned nap reserved a stack:\n{main}"
    );
}

/// A machine that waits inside a segment keeps the task and its thunk, and the
/// driving await (`axle_coro_await`) belongs to that thunk alone. Every other
/// consume is the shared await door, which parks the asking task and drives the
/// loop only when the asking frame has no task to park.
#[test]
fn test_spawn_of_a_machine_waiting_in_an_arm_drives_it_on_a_task() {
    let ir = raw_ir(SPAWN_INLINE_WAIT);
    let main = function_body(&ir, "main");
    assert_eq!(
        call_sites(main, "@axle_task_spawn_releasing(").len(),
        1,
        "the launch must take the task door:\n{main}"
    );
    assert!(
        call_sites(&ir, "@axle_coro_launch(").is_empty(),
        "a machine that waits inside a segment lost its stack:\n{ir}"
    );
    let thunk = spawn_thunk_body(&ir);
    assert_eq!(
        call_sites(thunk, "@axle_coro_create(").len(),
        1,
        "the worker must create the coroutine it runs:\n{thunk}"
    );
    assert_eq!(
        call_sites(thunk, "@axle_coro_await(").len(),
        1,
        "the worker must drive the coroutine on its own stack:\n{thunk}"
    );
    // Counting the whole module keeps the claim honest: the driving await is
    // emitted once, and the thunk is where it is.
    assert_eq!(
        call_sites(&ir, "@axle_coro_await(").len(),
        1,
        "exactly one site drives a coroutine directly:\n{ir}"
    );
}

/// `spawn sleep(ms)` runs no body: it is the timer, with neither a stack nor a
/// machine.
#[test]
fn test_spawn_of_a_native_with_a_suspend_form_is_that_form() {
    let ir = raw_ir(SPAWN_SLEEP);
    assert!(
        !call_sites(&ir, "@__axle_stdlib_concurrent_Async_sleep(").is_empty(),
        "`spawn sleep(ms)` must register a timer:\n{ir}"
    );
    for door in ["@axle_task_spawn_releasing(", "@axle_coro_launch("] {
        assert!(
            call_sites(&ir, door).is_empty(),
            "a timer needs no launch, and `{door}` minted one:\n{ir}"
        );
    }
}

/// A machine that calls another function that waits starts the callee's machine
/// itself: the call is no launch, and neither side gets a stack.
#[test]
fn test_a_waiting_call_inside_a_machine_starts_the_callee_in_place() {
    let ir = raw_ir(SPAWN_PLAIN_MACHINE);
    let machine = function_body(&ir, "chain$machine");
    for door in ["@axle_coro_create(", "@axle_coro_start(", "@axle_await("] {
        assert_eq!(
            call_sites(machine, door).len(),
            2,
            "each of the two naps must go through `{door}`:\n{machine}"
        );
    }
    for launch in ["@axle_coro_launch(", "@axle_task_spawn_releasing("] {
        assert!(
            call_sites(machine, launch).is_empty(),
            "a plain call was launched through `{launch}`:\n{machine}"
        );
    }
}

/// Inside a coroutine, an await is guarded by the non-driving readiness peek
/// (`axle_coro_is_done`) before it consumes the handle: re-entering the loop
/// from a running machine deadlocks, so the machine yields instead.
#[test]
fn test_an_await_inside_a_coroutine_is_guarded_by_a_readiness_peek() {
    let ir = raw_ir(MACHINE_AWAITS_A_TASK);
    let machine = function_body(&ir, "orchestrate$machine");
    assert!(
        !call_sites(machine, "@axle_coro_is_done(").is_empty(),
        "the re-entry guard must be a non-driving peek:\n{machine}"
    );
    assert!(
        !call_sites(machine, "@axle_await(").is_empty(),
        "the guarded consume must go through the shared door:\n{machine}"
    );
    assert!(
        call_sites(machine, "@axle_coro_await(").is_empty(),
        "a coroutine drove the loop from inside itself:\n{machine}"
    );
}

/// A launch written inside a coroutine takes the same doors as one written
/// anywhere else: the machine's frame is not a task, but the value it launches
/// is.
#[test]
fn test_a_spawn_inside_a_coroutine_takes_the_task_door() {
    let ir = raw_ir(MACHINE_AWAITS_A_TASK);
    let machine = function_body(&ir, "orchestrate$machine");
    assert_eq!(
        call_sites(machine, "@axle_task_spawn_releasing(").len(),
        1,
        "a `spawn` inside a coroutine is still a stackful task:\n{machine}"
    );
    assert!(
        call_sites(machine, "@axle_thread_spawn(").is_empty(),
        "a `spawn` inside a coroutine minted an OS thread:\n{machine}"
    );
}
