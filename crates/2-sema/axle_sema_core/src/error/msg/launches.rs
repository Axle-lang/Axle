//! Diagnostics of a launch whose handle outlives a value its task borrows
//! (E0769), and of a `synchronized` operand with nothing to lock (E0770).

use crate::error::diag::def_error;
use crate::error::SemanticError;

impl SemanticError {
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
}
