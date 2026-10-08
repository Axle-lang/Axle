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
    /// A `try (let r = …)` whose resources are closed at its exit.
    TryWithResources,
    /// A `synchronized` block, which releases its monitor at its exit.
    Synchronized,
    /// A `defer`, whose body runs at the scope's exit.
    Defer,
}

impl fmt::Display for ProtectedScope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            ProtectedScope::TryFinally => "try/finally",
            ProtectedScope::TryWithResources => "try-with-resources",
            ProtectedScope::Synchronized => "synchronized",
            ProtectedScope::Defer => "defer",
        })
    }
}

impl SemanticError {
    def_error!(
        async_await_in_loop() = E0721,
        "`await` inside a loop is not supported in an `async fn`",
        hint = "Hoist the awaited call out of the loop, or move the loop \
                into a plain function and reach it through `spawn` — a \
                spawned task owns its own frame, so the loop lives outside \
                the machine, which is flat and cannot resume mid-body. \
                Calling such a function directly is E0767 instead."
    );

    def_error!(
        async_await_in_protected(ctx: ProtectedScope) = E0722,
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
        async_without_await() = E0726,
        "`async fn` without a suspension point — the body never awaits",
        hint = "Either await something inside (`await f(...)`, \
                `t.timeout(ms)`, `await Async::sleep(ms)`) or drop the \
                `async` keyword — a never-suspending machine is a plain \
                function paying frame and handle overhead for nothing."
    );

    def_error!(
        async_direct_call_to_suspending(name: &str) = E0767,
        "`{name}` suspends, and an `async fn` cannot call it directly",
        hint = "Its frame can park — at an `await` of its own, or in a \
                wait on a channel, a lock, a latch or a blocking call, \
                which parks the caller's task. Under an `async fn` that \
                frame and the machine would share one stack, with no \
                suspend point between them. Reach `{name}` through `spawn`, \
                use its `…Async` form where it has one and `await` it, or \
                declare it `async fn` and `await` the call."
    );

    def_error!(
        async_direct_call_to_unnamed_suspending() = E0767,
        "this call suspends, and an `async fn` cannot make it directly",
        hint = "The callee's frame can park — at an `await` of its own, or \
                in a wait on a channel, a lock, a latch or a blocking call. \
                Under an `async fn` that frame and the machine would share \
                one stack, with no suspend point between them. Move the call \
                into a plain function and reach that function through `spawn`."
    );

    def_error!(
        async_synchronized_parks() = E0767,
        "entering `synchronized` can park, and an `async fn` cannot do it directly",
        hint = "The block waits for the monitor while another task holds it, \
                which parks the task driving this machine — with the machine's \
                frame on its stack and no suspend point between them. Move the \
                block into a plain function and reach that function through \
                `spawn`."
    );

    def_error!(
        synchronized_operand_not_a_reference(found: &str) = E0770,
        "`synchronized` keys its monitor on the operand's address, and this \
         operand — `{found}` — carries none",
        hint = "The block guards an object by its identity, so the operand's \
                value has to *be* an address. A primitive, a `string` or an \
                array slot is a value with no address to name, and the block \
                would take a monitor no other code can reach — exclusion that \
                reads as real and is not. A `ReentrantLock`, a `ReadWriteLock` \
                and a `Semaphore` are the same trap from the other side: they \
                are handles, so `synchronized (myLock)` keys on the handle \
                rather than on the lock `myLock.lock()` takes. Pass the object \
                the section protects, or take a lock through its own `lock()`."
    );

    def_error!(
        async_constructor_suspends(name: &str) = E0767,
        "the constructor of `{name}` suspends, and an `async fn` cannot \
         run it directly",
        hint = "A constructor whose body awaits drives the event loop from \
                its own native frame; under an `async fn` that frame and the \
                machine would share one stack, with no suspend point between \
                them. Build `{name}` in a plain function and reach that \
                function through `spawn`, or move the `await` out of the \
                constructor."
    );

    def_error!(
        async_destructor_suspends(name: &str) = E0767,
        "dropping `{name}` runs a destructor that suspends, and an `async fn` \
         cannot run it directly",
        hint = "The compiler runs the destructor where `{name}` goes out of \
                scope, on this machine's stack. One that parks — in a wait on a \
                channel, a lock, a latch or a blocking call — would leave the \
                machine's frame on that stack with no suspend point between \
                them. Make the destructor non-parking, or build and drop \
                `{name}` in a plain function and reach that function through \
                `spawn`."
    );

    def_error!(
        async_call_through_an_unnameable_target() = E0767,
        "this call's target is not a body the compiler can name, and an \
         `async fn` cannot make it",
        hint = "A call through a function value names no body this program \
                can read, so whether the callee leaves the stack at an \
                `await` cannot be decided — and a frame this machine shared \
                with it would park with no suspend point between them. Call \
                the function by name if it is a plain `fn` that does not \
                await, or move the call into a plain function and reach that \
                function through `spawn`."
    );

    def_error!(
        async_call_to_a_frame_holding_an_unnameable_call(name: &str) = E0767,
        "`{name}` runs a call the compiler cannot name, and an `async fn` \
         cannot reach it directly",
        hint = "A call through a function value inside `{name}` names no body \
                this program can read, so whether that body leaves the stack \
                at an `await` cannot be decided — and `{name}`'s frame shares \
                this machine's stack. Reach `{name}` through `spawn`, or call \
                the value's target by name."
    );

    def_error!(
        task_borrows_a_value_its_frame_frees(name: &str) = E0769,
        "the task borrows `{name}`, which this function keeps, and its handle \
         leaves the function",
        hint = "Whoever awaits the handle does so after `{name}`'s owner — this \
                function — is gone, while the task may still read it. Hand \
                `{name}` to the task — declare the parameter it fills `own` — or \
                `await` the handle before returning."
    );

    def_error!(
        task_handle_abandoned_while_borrowing(name: &str) = E0769,
        "the task borrows `{name}`, which this function keeps, and its handle is \
         never read on a path that leaves the function",
        hint = "The frame releases `{name}` on its way out while the task may \
                still read it, and a handle nothing awaits has no one to join \
                the task. Hand `{name}` to the task — declare the parameter it \
                fills `own` — or `await` the handle on every path out of the \
                function, the early `return` and the `throw` included."
    );

    def_error!(
        async_arena_alloc() = E0725,
        "arena allocation is not supported in an `async fn` body",
        hint = "The arena resets at every function exit and a suspension \
                IS an exit — the value would dangle across the `await`. \
                Use `new` (owned heap) instead."
    );
}
