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
        "`share` takes a new array, not one that already exists",
        hint = "Write `share new T[n]` where the array is created. A shared array keeps a \
                count of its owners beside its elements, and an array made with `new T[n]` \
                has no place for it."
    );

    def_error!(
        shared_array_element_owns(elem: &str) = E0766,
        "A shared array cannot hold `{elem}` elements, because they own memory",
        hint = "The last owner of a shared array frees the array, not what its elements \
                hold, so they must be numbers, `bool`, `char` or structs of those. \
                Otherwise put the array in a field of a class, and share an object of that \
                class."
    );

    def_error!(
        shared_array_element_over_aligned(elem: &str) = E0766,
        "A shared array cannot hold `{elem}` elements: the vector in them is too wide",
        hint = "The elements of a shared array are aligned on 16 bytes. Put the array in \
                a field of a class and share an object of that class, or store the lanes \
                one by one."
    );

    def_error!(
        shared_array_try_unwrap() = E0766,
        "`unshare` cannot take an array back",
        hint = "`unshare` gives back an object, not an array. Read and write the elements \
                through the shared array, or copy them into a new array."
    );

    def_error!(
        raw_ptr_op_outside_unsafe(op: &str) = E0707,
        "{op} works on a raw pointer, which is allowed only inside `unsafe {{ … }}`",
        hint = "Write it inside `unsafe {{ … }}` once you know that the pointer is valid, \
                or use an array or a `Buffer`, whose accesses are checked."
    );

    def_error!(
        address_of_outside_unsafe() = E0707,
        "`&` takes the address of a value, which is allowed only inside `unsafe {{ … }}`",
        hint = "Use the value itself: an object or an array passed to a function is lent, \
                not copied. Keep `&` for a C function, inside `unsafe {{ … }}`."
    );

    def_error!(
        word_access_not_a_byte_array(name: &str, ty_pretty: &str) = E0763,
        "`{name}` works on an array of bytes, but this value is `{ty_pretty}`",
        hint = "Pass a `u8[]` or an `i8[]`: one access covers several bytes, and the \
                length of the array is needed to check it."
    );

    def_error!(
        word_access_buffer_not_a_place(name: &str) = E0763,
        "`{name}` needs its array in a variable or a field",
        hint = "Store the array in a variable first, then pass the variable: both its \
                length and its content are read, so a call written here would run twice."
    );

    def_error!(
        unzeroed_allocation_outside_unsafe() = E0787,
        "`new unzeroed` gives an array with no defined values, which is allowed only \
         inside `unsafe {{ … }}`",
        hint = "Write `new T[n]` for an array filled with zeros, or write it inside \
                `unsafe {{ … }}` and fill every element before reading it."
    );

    def_error!(
        unchecked_index_outside_unsafe(name: &str) = E0708,
        "`{name}` does not check its index, so it is allowed only inside `unsafe {{ … }}`",
        hint = "Write `values[i]`, which checks the index, or call `{name}` inside \
                `unsafe {{ … }}` once you know that the index is valid."
    );
}
