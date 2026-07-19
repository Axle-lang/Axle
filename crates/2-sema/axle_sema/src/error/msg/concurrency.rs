//! Concurrency diagnostics — `spawn` borrow capture (E0509) and
//! double-await (E0510).
//!
//! Both rules belong to sema rather than codegen because the IR
//! shape they reject is sound LLVM that simply violates Axle's
//! thread / future ABI contracts:
//!
//! - **E0509** : `spawn f(&local)` would leak a stack-frame
//!   pointer to a worker thread whose lifetime is unbounded by
//!   the caller's frame. Reject at the call site so codegen
//!   never has to reason about escape-into-thread.
//! - **E0510** : a `Task<T>` handle is one-shot — the runtime
//!   drains the slot on the first `await`. A second await
//!   reads through a freed promise; the linear analyser tracks
//!   each future binding and rejects re-await with a clear hint.

use crate::error::diag::def_error;
use crate::error::SemanticError;

impl SemanticError {
    def_error!(
        spawn_borrows_caller_local(name: &str) = E0509,
        "`spawn` argument borrows caller-local '{name}' — the spawned \
         thread can outlive this stack frame, leaving the pointer dangling",
        hint = "Pass the value by ownership (clone or move onto the heap) \
                instead of `&{name}`; references to caller-locals can't \
                cross thread boundaries."
    );

    def_error!(
        await_consumed_future(name: &str) = E0510,
        "'{name}' is consumed a second time — a `Task<T>` / `Future<T>` \
         handle is one-shot",
        hint = "Bind the result once: `let v = {name}.join();` (Task) or \
                `let v = await {name};` (Future), then reuse `v`. \
                Re-consuming the same handle reads through a drained slot."
    );

    def_error!(
        await_on_task(found: &str) = E0719,
        "`await` on a `{found}` — a Task runs on an OS thread and is \
         joined, not awaited",
        hint = "Use `.join()` to block on the thread and take its result: \
                `let v = t.join();`. `await` is reserved for the async \
                world (`Future<T>`)."
    );

    def_error!(
        await_non_future(found: &str) = E0728,
        "`await` on a `{found}` — `await` is reserved for `Future<T>` \
         values produced by an `async fn` call",
        hint = "If the value is already resolved (e.g. the result of \
                `fut.timeout(ms)`), drop the `await`; only an `async fn` \
                call yields a `Future<T>` to await."
    );

    def_error!(
        handle_type_not_portable(verb: &str, found: &str) = E0729,
        "`{verb}` of a `{found}` — its result type can't ride the uniform \
         `i64` task/future handle ABI",
        hint = "The spawn thunk widens the result to an `i64` and `await` \
                narrows it back; only integer / float scalars, heap or \
                borrowed pointers, strings, stdlib handles, and \
                struct / tuple / fixed-array values round-trip. Box the \
                value behind a heap pointer (`new`) and \
                spawn / await that instead."
    );

    def_error!(
        join_on_future(found: &str) = E0719,
        "`.join()` on a `{found}` — a Future is an async state machine \
         and is awaited, not joined",
        hint = "Use `await` to drive the machine to completion: \
                `let v = await f;`. `.join()` is reserved for the thread \
                world (`Task<T>`)."
    );

    def_error!(
        timeout_arity(got: usize) = E0006,
        "`timeout` takes exactly 1 argument (timeout in ms), got {got}",
        hint = "Write `fut.timeout(500)` — it yields the Future's value, \
                or throws `TimeoutException` on expiry (catch it with \
                `try`/`catch`)."
    );

    def_error!(
        task_method_not_found(method: &str) = E0001,
        "`Task<T>` has no method '{method}'",
        hint = "The Task surface is `.join()` (block + take the result, \
                one-shot) and `.isAlive()` (non-consuming liveness peek)."
    );

    def_error!(
        spawn_requires_call() = E0001,
        "`spawn` requires a function, method, or constructor call",
        hint = "Use `spawn f(args)`, `spawn obj.method(args)`, or `spawn new T(args)` — \
                bare values can't be scheduled."
    );
}
