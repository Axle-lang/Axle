//! Memory-safety diagnostics — the `unsafe` gate and what it does not
//! license. Raw `ptr<T>` deref and `i64 ↔ ptr<T>` casts are only legal
//! inside an `unsafe { … }` block (E0707), and so are the two
//! bounds-guard-skipping intrinsics (E0708), so the unchecked surface stays
//! confined and grep-exhaustive. Inside the block, `unsafe` waives the
//! bounds guard and nothing else: the element-ownership rewrites key on node
//! shape, so an unchecked access carries exactly the bookkeeping its checked
//! spelling does.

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

    def_error!(
        word_access_not_a_byte_array(name: &str, ty_pretty: &str) = E0763,
        "`{name}` reads or writes a byte buffer, and `{ty_pretty}` is not one",
        hint = "pass a `u8[]` or `i8[]` — a word access spans bytes, so the                 buffer's elements must be bytes and its length must be known."
    );

    def_error!(
        word_access_buffer_not_a_place(name: &str) = E0763,
        "`{name}` needs its buffer as a variable or a field, not a computed value",
        hint = "bind the buffer to a local first: the access reads its length                 and its address, and must not evaluate the expression twice."
    );

    def_error!(
        unchecked_index_outside_unsafe(name: &str) = E0708,
        "`{name}` skips the array bounds guard and is only allowed inside an \
         `unsafe {{ … }}` block",
        hint = "index with `arr[i]` for a bounds-checked read/write, or wrap \
                the call in `unsafe {{ … }}` once you have proven `0 ≤ i < \
                arr.length` yourself."
    );
}
