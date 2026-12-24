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
        "`spawn` argument borrows the caller's local `{name}`, which the task may outlive",
        label = "borrowed from this frame",
        hint = "Pass `{name}` by ownership instead, cloning it or moving it to the \
                heap. A reference to a local cannot outlive the frame that owns it."
    );

    def_error!(
        launch_argument_borrowed(name: &str) = E0509,
        "`{name}` is only borrowed here, but the thread or task launched with it keeps reading it",
        label = "borrowed here, not handed over",
        hint = "Hold `{name}` as a `Shared<T>`, so the task keeps its own count, or \
                take it as `own` and hand it over. The task then owns it and \
                releases it when it ends."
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
        "`{verb}` of a `{found}` is not allowed, because its result cannot cross a task boundary",
        hint = "Return a number, `bool`, `char`, `string`, pointer, class, tuple or \
                array instead. A SIMD vector, a function value, a range, a nullable \
                or a nested `Future` cannot leave a task, so wrap it in a class \
                built with `new` and return that."
    );

    def_error!(
        future_handle_crosses_launch(verb: &str, found: &str) = E0729,
        "`{verb}` passes a `{found}` to another task, but a `Future<T>` cannot leave the task that created it",
        label = "a future handed to another task",
        hint = "A handle is a key into its minter's own table, and the key does not \
                migrate: on another carrier it names nothing. Consume it here \
                (`let v = await f;`) and pass the value, or launch the work from the \
                task that will consume the handle."
    );

    def_error!(
        timeout_arity(got: usize) = E0006,
        "`timeout` takes one argument, the time in milliseconds, but got {got}",
        hint = "Write `await t.timeout(500)` — it yields the handle's value, or \
                throws `TimeoutException` on expiry (catch it with \
                `try`/`catch`)."
    );

    def_error!(
        timeout_without_await() = E0728,
        "`.timeout(ms)` bounds a wait, and nothing here waits for it",
        label = "a deadline with no `await`",
        hint = "Write `await t.timeout(500)`: `await` is the one word that waits, \
                and `.timeout(ms)` gives it the deadline."
    );

    def_error!(
        join_on_future() = E0719,
        "`join()` is not a method of `Future<T>`",
        label = "`join` called on a future",
        hint = "Write `let v = await t;` to consume a future. `join()` is for \
                `Thread`: it blocks the calling thread until the thread ends."
    );

    def_error!(
        await_on_thread() = E0719,
        "`await` is not a method of `Thread`",
        label = "`await` applied to a thread",
        hint = "Write `t.join()` to wait for a thread. `await` is for `Future<T>`, \
                which parks the task without blocking its thread."
    );

    def_error!(
        future_method_not_found(method: &str) = E0001,
        "`Future<T>` has no method `{method}`",
        hint = "A future is consumed with `await`. Its other methods are the \
                non-consuming `.isAlive()` and `.timeout(ms)`, the deadline an \
                `await` waits for (`await t.timeout(ms)`)."
    );

    def_error!(
        is_alive_arity(got: usize) = E0006,
        "`isAlive` takes no arguments, but got {got}",
        hint = "Write `t.isAlive()` — it is a non-consuming liveness peek."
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
        hint = "Pass a function name as `f`, as in `{verb}(f, args…)`. A closure or \
                a function value carries an environment a thread cannot receive, so \
                pass the values it needs as arguments after `f`."
    );
}
