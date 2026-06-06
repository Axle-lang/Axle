//! Memory-safety diagnostics — the `unsafe` gate on raw-pointer
//! operations. Raw `ptr<T>` deref and `i64 ↔ ptr<T>` casts are only
//! legal inside an `unsafe { … }` block; outside one they surface as
//! E0707 so the unchecked surface stays confined and grep-exhaustive.

use crate::error::diag::def_error;
use crate::error::SemanticError;

impl SemanticError {
    def_error!(
        raw_ptr_op_outside_unsafe(op: &str) = E0707,
        "{op} is a raw-pointer operation and is only allowed inside an \
         `unsafe {{ … }}` block",
        hint = "wrap the operation in `unsafe {{ … }}` if you have verified \
                its safety, or use a bounds-checked `Buffer` / array instead \
                of a raw `ptr<T>`."
    );
}
