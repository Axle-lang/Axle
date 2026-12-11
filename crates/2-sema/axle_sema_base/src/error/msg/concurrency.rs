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
//! - **E0728** — `await` on something that is not a `Future<T>`.
//! - **E0729** — a handle payload with no defined `i64` transport out of the
//!   task, and a `Future<T>` handle handed into another one.

use crate::error::diag::def_error;
use crate::error::SemanticError;

impl SemanticError {
    def_error!(
        spawn_borrows_caller_local(name: &str) = E0509,
        "`spawn` argument borrows caller-local '{name}' — the spawned \
         task runs on its own stack and can outlive this frame, leaving \
         the pointer dangling",
        hint = "Pass the value by ownership (clone or move onto the heap) \
                instead of `&{name}`; a reference to a caller-local can't \
                outlive the frame that owns it."
    );

    def_error!(
        launch_argument_borrowed(name: &str) = E0509,
        "`{name}` is only borrowed here, and a thread or task launched with it \
         keeps reading it after the call that lent it has ended",
        hint = "Hold '{name}' as a `Shared<T>` so the task keeps a count of its \
                own, or take it as `own` and hand it over: the task then becomes \
                its only owner and releases it when it ends."
    );

    def_error!(
        await_consumed_future(name: &str) = E0510,
        "'{name}' is consumed a second time — a `Future<T>` handle is one-shot",
        hint = "Bind the result once: `let v = await {name};`, then reuse \
                `v`. Re-consuming the same handle reads through a drained \
                slot."
    );

    def_error!(
        await_non_future(found: &str) = E0728,
        "`await` on a `{found}` — `await` takes a `Future<T>`",
        hint = "Only a call to an `async fn` or a `spawn` yields a \
                `Future<T>`. If the value is already resolved (e.g. the \
                result of `t.timeout(ms)`), drop the `await`."
    );

    def_error!(
        handle_type_not_portable(verb: &str, found: &str) = E0729,
        "`{verb}` of a `{found}` — its result type can't ride the uniform \
         `i64` handle ABI",
        hint = "The spawn thunk widens the result to an `i64` and `await` \
                narrows it back. Scalars, strings, raw `ptr`s, heap, shared, \
                weak and borrowed pointers, class values and stdlib handles, \
                tuples and arrays round-trip; a SIMD vector, a function \
                value, a range, a nullable and a nested `Future` do not. \
                Return one of the former — a class wrapping the value, \
                built with `new`, carries any of the latter."
    );

    def_error!(
        future_handle_crosses_launch(verb: &str, found: &str) = E0729,
        "`{verb}` hands a `{found}` to another task — a `Future<T>` handle does not \
         leave the task, thread or loop that minted it",
        hint = "A handle is a key into its minter's own table, and the key does not \
                migrate: on another carrier it names nothing. Consume it here \
                (`let v = await f;`) and pass the value, or launch the work from the \
                task that will consume the handle."
    );

    def_error!(
        timeout_arity(got: usize) = E0006,
        "`timeout` takes exactly 1 argument (timeout in ms), got {got}",
        hint = "Write `t.timeout(500)` — it yields the handle's value, or \
                throws `TimeoutException` on expiry (catch it with \
                `try`/`catch`)."
    );

    def_error!(
        join_on_future() = E0719,
        "`join()` is not a `Future<T>` verb — a future is consumed with `await`",
        hint = "Write `let v = await t;`. `join()` blocks the calling thread \
                and belongs to `Thread`, which owns a platform thread; a \
                future parks cooperatively on the event loop and frees its \
                thread while it waits."
    );

    def_error!(
        await_on_thread() = E0719,
        "`await` is not a `Thread` verb — a thread is consumed with `join()`",
        hint = "Write `t.join()`. A `Thread` owns a platform thread and is \
                waited for by blocking; `await` parks cooperatively and \
                belongs to `Future<T>`."
    );

    def_error!(
        future_method_not_found(method: &str) = E0001,
        "`Future<T>` has no method '{method}'",
        hint = "A future is consumed with `await`; its methods are the \
                non-consuming `.isAlive()` and the bounded `.timeout(ms)`. \
                `.join()` belongs to `Thread`."
    );

    def_error!(
        is_alive_arity(got: usize) = E0006,
        "`isAlive` takes no arguments, got {got}",
        hint = "Write `t.isAlive()` — it is a non-consuming liveness peek."
    );

    def_error!(
        spawn_requires_call() = E0001,
        "`spawn` requires a function, method, or constructor call",
        hint = "Use `spawn f(args)`, `spawn obj.method(args)`, or `spawn new T(args)` — \
                bare values can't be scheduled."
    );

    def_error!(
        thread_run_requires_entry(verb: &str) = E0006,
        "`{verb}` requires an entry function and its arguments",
        hint = "Write `{verb}(f, args…)` — `f` names the function the new \
                thread runs, and the values after it are what `f` is called \
                with."
    );

    def_error!(
        thread_run_entry_not_named(verb: &str) = E0001,
        "`{verb}` requires a named function or static method as its entry",
        hint = "Write `{verb}(f, args…)` with `f` a function name. A \
                closure or a function value carries an environment, and a \
                thread's entry is one word of code called with the argument \
                block — pass the values it should see as `{verb}` arguments \
                instead."
    );
}
