//! Diagnostics of a launch whose handle outlives a value its task borrows
//! (E0769), and of a `synchronized` operand with nothing to lock (E0770).

use crate::error::diag::def_error;
use crate::error::SemanticError;

impl SemanticError {
    def_error!(
        synchronized_operand_not_a_reference(found: &str) = E0770,
        "`synchronized` needs an object, but this value is `{found}`",
        label = "a value with no identity",
        hint = "Pass the object to protect, as in `synchronized (account)`: two threads \
                must name the same object, and a number, a `string` or an element of an \
                array is only a value. For a `ReentrantLock`, a `ReadWriteLock` or a \
                `Semaphore`, call its own `lock()`."
    );

    def_error!(
        task_borrows_a_value_its_frame_frees(name: &str) = E0769,
        "The task uses `{name}`, which this function releases, but the function returns \
         before the task ends",
        label = "the future leaves the function here",
        hint = "Declare the parameter that `{name}` comes from as `own`, so that the task \
                owns it, or `await` the future before returning."
    );

    def_error!(
        task_handle_abandoned_while_borrowing(name: &str) = E0769,
        "The task uses `{name}`, which this function releases, and some path never awaits it",
        label = "the future is created here",
        hint = "`await` the future on every path, `return` and `throw` included, or \
                declare the parameter that `{name}` comes from as `own`."
    );
}
