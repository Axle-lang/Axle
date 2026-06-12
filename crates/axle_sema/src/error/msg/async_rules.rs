//! Async state-machine structural diagnostics (E0721 .. E0725) —
//! the shapes `hir_checks::async_check` rejects before the
//! async-lowering transform rewrites an `async fn` body.

use crate::error::diag::def_error;
use crate::error::SemanticError;

impl SemanticError {
    def_error!(
        async_await_in_loop() = E0721,
        "`await` inside a loop is not supported in an `async fn`",
        hint = "Hoist the awaited call out of the loop, or move the loop \
                into a separate (non-async) function and await its result \
                once. Loop-resumable state machines are queued."
    );

    def_error!(
        async_await_in_protected(ctx: &str) = E0722,
        "`await` inside a `{ctx}` block is not supported in an `async fn`",
        hint = "A suspension exits the function, so the `{ctx}` scope \
                would trigger at every await. Await before entering the \
                block and pass the value in."
    );

    def_error!(
        async_main() = E0723,
        "`main` cannot be an `async fn`",
        hint = "The process entry point runs eagerly. Keep `main` \
                synchronous and await your async functions inside it."
    );

    def_error!(
        spawn_async_fn() = E0724,
        "`spawn` cannot schedule an `async fn`",
        hint = "An async fn is already concurrent on its own terms — call \
                it and `await` the Future. To force a worker thread, wrap \
                the await in a regular fn and spawn that."
    );

    def_error!(
        async_without_await() = E0726,
        "`async fn` without a suspension point — the body never awaits",
        hint = "Either await something inside (`await f(...)`, \
                `t.join()`, `fut.orElseTimeout(...)`, \
                `await asyncSleep(ms)`) or drop the `async` keyword — \
                a never-suspending machine is a plain function paying \
                frame and handle overhead for nothing."
    );

    def_error!(
        async_arena_alloc() = E0725,
        "arena allocation is not supported in an `async fn` body",
        hint = "The arena resets at every function exit and a suspension \
                IS an exit — the value would dangle across the `await`. \
                Use `new` (owned heap) instead."
    );
}
