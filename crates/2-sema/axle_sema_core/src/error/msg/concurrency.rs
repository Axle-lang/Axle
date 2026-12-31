//! Concurrency diagnostics — the capture, handle-verb and handle-payload
//! rules the surface rests on.
//!
//! They belong to sema rather than codegen because the shapes they reject
//! are sound LLVM that violates Axle's concurrency contracts — a task ABI
//! nothing in the IR names, or a consumption the runtime would answer with a
//! stale slot.
//!
//! - **E0001** — the call is not one the surface admits: `spawn` of
//!   something that is not a call, and a method a `Future<T>` does not have.
//! - **E0006** — arity: `timeout(ms)` takes one argument, `isAlive()` takes
//!   none, and `Thread::run` needs an entry function.
//! - **E0509** — a launch argument the task cannot keep alive: `spawn f(&local)`
//!   would leak a stack-frame pointer onto a task stack the caller's frame does
//!   not bound, and a borrowed object handed to a thread or task is read after
//!   the call that lent it has ended.
//! - **E0510** — a `Future<T>` handle is one-shot: a second `await` reads
//!   through an entry the runtime already released.
//! - **E0719** — the wrong consuming verb, both ways: `.join()` on a
//!   `Future<T>`, `await` on a `Thread`.
//! - **E0728** — `await` on something that is not a `Future<T>`, and a
//!   `.timeout(ms)` nothing awaits.
//! - **E0729** — a handle payload with no defined `i64` transport out of the
//!   task, and a `Future<T>` handle handed into another one.

use crate::error::diag::def_error;
use crate::error::SemanticError;

impl SemanticError {
    def_error!(
        spawn_borrows_caller_local(name: &str) = E0509,
        "The task uses `{name}`, which this function may release before the task ends",
        label = "borrowed from this frame",
        hint = "Give `{name}` to the task with an `own` parameter, or pass a copy: a task \
                may run longer than the function that launched it."
    );

    def_error!(
        launch_argument_borrowed(name: &str, owner: &str) = E0509,
        "`{name}` belongs to the caller, which may release it before this task or thread ends",
        label = "borrowed here, not handed over",
        hint = "Pass a copy, such as the object `clone()` returns; or pass a `Shared<T>`, so \
                that the task keeps the object alive; or declare the parameter `own {owner}`, \
                so that this function owns it and can give it to the task."
    );

    def_error!(
        await_consumed_future(name: &str) = E0510,
        "`{name}` is awaited a second time, but a `Future<T>` can be awaited only once",
        label = "consumed again here",
        hint = "Await `{name}` once, with `let v = await {name};`, and use `v` \
                for every later read."
    );

    def_error!(
        await_non_future(found: &str) = E0728,
        "`await` needs a `Future<T>`, but this value is a `{found}`",
        label = "not a future",
        hint = "`spawn` and `Future::all` yield a `Future<T>`. A value that is already there needs no `await`."
    );

    def_error!(
        handle_type_not_portable(verb: &str, found: &str) = E0729,
        "`{verb}` of a `{found}` is not allowed: a task cannot give back this type",
        hint = "Return a number, `bool`, `char`, `string`, `ptr`, an object, a tuple or \
                an array. A SIMD vector, a function, a range, a `T | null` or another \
                `Future` cannot leave a task: put it in a field of a class, and return the \
                object."
    );

    def_error!(
        future_handle_crosses_launch(verb: &str, found: &str) = E0729,
        "`{verb}` passes a `{found}` to another task, but a `Future<T>` cannot leave the \
         task that created it",
        label = "a future handed to another task",
        hint = "A future can be awaited only where it was created. Await it here and pass \
                the result (`let v = await f;`), or launch the work from the task that \
                will await it."
    );

    def_error!(
        timeout_arity(got: usize) = E0006,
        "`timeout` takes one argument, the time in milliseconds, but got {got}",
        hint = "Write `await f.timeout(500)`, with the limit in milliseconds. It gives \
                the result, or raises `TimeoutException` when the time is up."
    );

    def_error!(
        timeout_without_await() = E0728,
        "`.timeout(ms)` does nothing without an `await`",
        label = "a deadline with no `await`",
        hint = "Write `await f.timeout(500)`: `await` is what waits, and `.timeout(ms)` \
                only says for how long."
    );

    def_error!(
        join_on_future() = E0719,
        "`join()` is not a method of `Future<T>`",
        label = "`join` called on a future",
        hint = "Write `let v = await f;`. `join()` is for a `Thread`: it blocks the \
                calling thread until the other one ends."
    );

    def_error!(
        await_on_thread() = E0719,
        "`await` is not a method of `Thread`",
        label = "`await` applied to a thread",
        hint = "Write `t.join()` to wait for a thread. `await` is for a `Future<T>`: it \
                suspends the task and leaves its thread free."
    );

    def_error!(
        future_method_not_found(method: &str) = E0001,
        "`Future<T>` has no method `{method}`",
        hint = "Read the result with `await f`, bound the wait with `await \
                f.timeout(ms)`, or ask whether the work is still running with \
                `f.isAlive()`."
    );

    def_error!(
        is_alive_arity(got: usize) = E0006,
        "`isAlive` takes no arguments, but got {got}",
        hint = "Write `f.isAlive()`. It only asks whether the work is still running, and \
                the future can still be awaited after."
    );

    def_error!(
        spawn_requires_call() = E0001,
        "`spawn` needs a function, method or constructor call",
        label = "not a call",
        hint = "Write `spawn f(args)`, `spawn obj.method(args)` or `spawn new T(args)`. \
                A bare value cannot be scheduled."
    );

    def_error!(
        thread_run_requires_entry(verb: &str) = E0006,
        "`{verb}` needs an entry function and its arguments",
        hint = "Write `{verb}(f, args…)`, where `f` is the function the new thread \
                runs and the values after it are passed to `f`."
    );

    def_error!(
        thread_run_entry_not_named(verb: &str) = E0001,
        "`{verb}` needs a named function or static method as its entry",
        label = "not a named function",
        hint = "Pass the name of a function: `{verb}(f, args…)`. A lambda may hold \
                variables of this function, which a thread cannot receive, so pass the \
                values it needs as arguments after `f`."
    );
}
