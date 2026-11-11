//! Which runtime entry a launch takes, and which door consumes the handle it
//! mints — read off the emitted IR.
//!
//! A stackful task, a coroutine and an OS thread all mint the same `i64` handle,
//! and two of the three launch doors have the same signature. A launch sent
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
/// `spawn asyncFn(...)` — the call types as `Future<T>` and mints a task whose
/// body drives the coroutine.
const SPAWN_ASYNC: &str = "tests/samples/compile_pass/concurrency/spawn_async_worker.axle";
/// A plain `async fn` called directly, awaited from a frame that is not a task.
const ASYNC_CALLED: &str = "tests/samples/compile_pass/concurrency/async_awaits_future.axle";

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

/// `spawn asyncFn(…)` mints a stackful **task** whose thunk drives the
/// coroutine to its result on the task's own stack. The call site is
/// indistinguishable from `spawn fn(…)` without the IR, and it must be: the
/// handle's backing, not the callee's body, decides that `await` may consume it.
#[test]
fn test_spawn_of_an_async_fn_still_mints_a_task() {
    let ir = raw_ir(SPAWN_ASYNC);
    let main = function_body(&ir, "main");
    assert_eq!(
        call_sites(main, "@axle_task_spawn_releasing(").len(),
        1,
        "`spawn asyncFn()` must launch on the task door:\n{main}"
    );
    assert!(
        call_sites(main, "@axle_coro_create(").is_empty(),
        "the coroutine must be created by the worker, not by the launcher:\n{main}"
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
}

/// The driving await (`axle_coro_await`) belongs to the `spawn asyncFn()` thunk
/// alone. Every other consume — of a task or of a coroutine — is the shared
/// await door, which parks the asking task and drives the loop only when the
/// asking frame has no task to park.
#[test]
fn test_only_a_spawned_async_thunk_drives_the_loop_directly() {
    let ir = raw_ir(SPAWN_ASYNC);
    let main = function_body(&ir, "main");
    assert_eq!(
        call_sites(main, "@axle_await(").len(),
        1,
        "the launcher must consume the handle through the shared door:\n{main}"
    );
    assert!(
        call_sites(main, "@axle_coro_await(").is_empty(),
        "the launcher drove the coroutine itself:\n{main}"
    );
    // Counting the whole module keeps the claim honest: the driving await is
    // emitted once, and the thunk is where it is.
    assert_eq!(
        call_sites(&ir, "@axle_coro_await(").len(),
        1,
        "exactly one site drives a coroutine directly:\n{ir}"
    );
}

/// A plain `async fn` called directly is created lazily by its caller and
/// awaited through the shared door — the frame `main` holds is not a task, so
/// nothing is parked.
#[test]
fn test_a_directly_called_async_fn_is_created_and_awaited() {
    let ir = raw_ir(ASYNC_CALLED);
    let main = function_body(&ir, "main");
    assert_eq!(
        call_sites(main, "@axle_coro_create(").len(),
        1,
        "the caller must create the coroutine:\n{main}"
    );
    assert_eq!(
        call_sites(main, "@axle_await(").len(),
        1,
        "the caller must consume the handle through the shared door:\n{main}"
    );
}

/// Inside a coroutine, an await is guarded by the non-driving readiness peek
/// (`axle_coro_is_done`) before it consumes the handle: re-entering the loop
/// from a running machine deadlocks, so the machine yields instead.
#[test]
fn test_an_await_inside_a_coroutine_is_guarded_by_a_readiness_peek() {
    let ir = raw_ir(ASYNC_CALLED);
    let machine = function_body(&ir, "orchestrate");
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
    let ir = raw_ir(ASYNC_CALLED);
    let machine = function_body(&ir, "orchestrate");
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
