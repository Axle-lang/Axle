//! Async state-machine structural diagnostics (E0721 .. E0767) —
//! the shapes `hir_checks::async_check` rejects before the
//! async-lowering transform rewrites an `async fn` body — and E0769, the
//! launch whose handle outlives a value its task borrows, which the same
//! check refuses in any body.

use std::fmt;

use crate::error::diag::def_error;
use crate::error::SemanticError;

/// A scope whose cleanup would replay at every suspension of an `async fn`
/// machine — the construct E0722 names. The check picks the variant; its
/// spelling in the diagnostic lives here, beside the message it completes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProtectedScope {
    /// A `try` carrying a `finally` block.
    TryFinally,
    /// A `synchronized` block, which releases its monitor at its exit.
    Synchronized,
    /// A `defer`, whose body runs at the scope's exit.
    Defer,
}

impl fmt::Display for ProtectedScope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            ProtectedScope::TryFinally => "try/finally",
            ProtectedScope::Synchronized => "synchronized",
            ProtectedScope::Defer => "defer",
        })
    }
}

impl SemanticError {
    def_error!(
        async_await_in_loop() = E0721,
        "`await` inside a loop is not supported in an `async fn`",
        label = "awaited inside this loop",
        hint = "Await the value before the loop, or move the loop into a plain \
                function and reach it through `spawn`. Calling that function \
                directly is E0767."
    );

    def_error!(
        async_await_in_protected(ctx: ProtectedScope) = E0722,
        "`await` inside a `{ctx}` block is not supported in an `async fn`",
        label = "awaited inside this block",
        hint = "Await before entering the block, then pass the value in. A \
                suspension leaves the function, so the `{ctx}` block would \
                run at every `await`."
    );

    def_error!(
        async_main() = E0723,
        "`main` cannot be an `async fn`",
        hint = "Remove `async` from `main`, and call your async functions from \
                it with a blocking wait."
    );

    def_error!(
        async_without_await() = E0726,
        "`async fn` never suspends, because its body has no `await`",
        hint = "Add an `await` (for example `await f(...)` or `await \
                Async::sleep(ms)`), or drop `async` and make it a plain `fn`."
    );

    def_error!(
        async_direct_call_to_suspending(name: &str) = E0767,
        "`{name}` can suspend, so an `async fn` cannot call it directly",
        label = "calls `{name}`, which can suspend",
        hint = "Reach `{name}` through `spawn`, use its `...Async` form and \
                `await` it, or declare `{name}` as `async fn` and `await` the call."
    );

    def_error!(
        async_direct_call_to_unnamed_suspending() = E0767,
        "This call can suspend, so an `async fn` cannot make it directly",
        label = "this call can suspend",
        hint = "Move the call into a plain function, and reach that function \
                through `spawn`."
    );

    def_error!(
        async_synchronized_parks() = E0767,
        "Entering `synchronized` can park, so an `async fn` cannot enter it directly",
        label = "the monitor is taken here",
        hint = "Move the block into a plain function, and reach that function \
                through `spawn`."
    );

    def_error!(
        synchronized_operand_not_a_reference(found: &str) = E0770,
        "`synchronized` needs an object, but this operand is `{found}`, which has no identity",
        label = "a value with no identity",
        hint = "Pass the object the section protects, such as `synchronized (account)`. \
                A number, a `string` or an array slot has no identity to lock, and \
                a `ReentrantLock`, `ReadWriteLock` or `Semaphore` is a handle: call \
                its own `lock()` instead."
    );

    def_error!(
        async_constructor_suspends(name: &str) = E0767,
        "The constructor of `{name}` can suspend, so an `async fn` cannot run it directly",
        label = "constructs `{name}`, which can suspend",
        hint = "Build `{name}` in a plain function and reach that function through \
                `spawn`, or remove the `await` from the constructor."
    );

    def_error!(
        async_destructor_suspends(name: &str) = E0767,
        "Dropping `{name}` runs a destructor that can suspend, so an `async fn` cannot drop it directly",
        hint = "The destructor runs where `{name}` leaves scope. Make it \
                non-suspending, or build and drop `{name}` in a plain function \
                and reach that function through `spawn`."
    );

    def_error!(
        async_call_through_an_unnameable_target() = E0767,
        "This call's target is a function value, so the compiler cannot tell whether it suspends",
        label = "calls a function value",
        hint = "Call the function by its name if it is a plain `fn` that does not \
                `await`, or move the call into a plain function and reach that \
                function through `spawn`."
    );

    def_error!(
        async_call_to_a_frame_holding_an_unnameable_call(name: &str) = E0767,
        "`{name}` calls a function value, so the compiler cannot tell whether it suspends",
        hint = "Reach `{name}` through `spawn`, or call the function inside it \
                by its name."
    );

    def_error!(
        task_borrows_a_value_its_frame_frees(name: &str) = E0769,
        "The task borrows `{name}`, and this function returns the task's handle",
        label = "the handle leaves the function here",
        hint = "Declare the parameter that `{name}` arrives through as `own`, so \
                the task owns it, or `await` the handle before returning."
    );

    def_error!(
        task_handle_abandoned_while_borrowing(name: &str) = E0769,
        "The task borrows `{name}`, and its handle is not awaited on every exit",
        label = "the handle is declared here",
        hint = "Declare the parameter that `{name}` arrives through as `own`, so \
                the task owns it, or `await` the handle on every path out of the \
                function, including `return` and `throw`."
    );

    def_error!(
        async_arena_alloc() = E0725,
        "Arena allocation is not supported in an `async fn` body",
        label = "allocated in the arena here",
        hint = "Allocate with `new` instead. The arena is released at every \
                suspension, so a value in it would dangle after an `await`."
    );
}
