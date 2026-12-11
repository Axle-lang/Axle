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
        shared_array_not_allocated_here() = E0766,
        "`share` takes an array only as it is allocated",
        hint = "Write the allocation inside the call — `share new T[n]`: the \
                array is then allocated in the shared tier, where its count lives. An \
                array allocated elsewhere is released by its own tier."
    );

    def_error!(
        shared_array_element_owns(elem: &str) = E0766,
        "a `Shared<{elem}[]>` cannot release its elements",
        hint = "A shared array's last owner frees the buffer and nothing inside it, so \
                its elements must own nothing — numbers, `bool`, `char`, or a struct of \
                those. Share a class holding the array instead."
    );

    def_error!(
        shared_array_element_over_aligned(elem: &str) = E0766,
        "a `Shared<{elem}[]>` cannot align its elements",
        hint = "A shared array's elements sit at a 16-byte alignment, and `{elem}` holds a \
                SIMD vector wider than that. Share a class holding the array instead, or \
                store the lanes as scalars."
    );

    def_error!(
        shared_array_try_unwrap() = E0766,
        "`unshare` does not take a `Shared<T[]>`",
        hint = "The transition copies a class payload out of the shared block; an array \
                has no class layout to copy. Read or write the array through the handle."
    );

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
        hint = "pass a `u8[]` or `i8[]` — a word access spans bytes, so the \
                buffer's elements must be bytes and its length must be known."
    );

    def_error!(
        word_access_buffer_not_a_place(name: &str) = E0763,
        "`{name}` needs its buffer as a variable or a field, not a computed value",
        hint = "bind the buffer to a local first: the access reads its length \
                and its address, and must not evaluate the expression twice."
    );

    def_error!(
        unzeroed_allocation_outside_unsafe() = E0787,
        "`new unzeroed` leaves its slots unwritten and is only allowed inside an \
         `unsafe {{ … }}` block",
        hint = "write `new T[n]` for slots that start zeroed, or wrap the \
                allocation in `unsafe {{ … }}` once every slot is written \
                before it is read."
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
