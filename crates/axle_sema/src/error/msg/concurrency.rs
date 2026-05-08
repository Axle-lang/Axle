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
//! - **E0510** : a `Future<T>` handle is one-shot — the runtime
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
        "`await` on '{name}' after it was already awaited — \
         each `Future<T>` is a one-shot consumable",
        hint = "Bind the awaited result once: `let v = {name}.await(); ... v ...`. \
                Re-awaiting the same handle reads through a drained slot."
    );

    def_error!(
        spawn_requires_call() = E0001,
        "`spawn` requires a function, method, or constructor call",
        hint = "Use `spawn f(args)`, `spawn obj.method(args)`, or `spawn new T(args)` — \
                bare values can't be scheduled."
    );
}
