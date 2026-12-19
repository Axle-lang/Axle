//! Bounds-checking diagnostics — provable out-of-range / negative /
//! unprovable index access, plus const-folded integer overflow and the
//! allocation counts no buffer can be sized for.

use axle_diagnostics::Span;

use crate::error::diag::def_error;
use crate::error::{ErrorCode, SemanticError};

impl SemanticError {
    def_error!(
        index_out_of_bounds(lo: i128, hi: i128, len: u64) = E0293,
        "Index range `{lo}..{hi}` is out of bounds for an array of length `{len}`",
        label = "reaches past the end of the array",
        hint = "Check the index against the array size before reading it, or keep \
                the index below `{len}`."
    );

    /// Index proven negative.
    pub fn index_negative(span: Span) -> Self {
        Self::new(ErrorCode::E0294, "Array index is negative", span)
            .with_primary_label("this index is below zero")
            .with_hint("Start the index at 0, or guard it with `if (i >= 0)` before the access.")
    }

    def_error!(
        const_int_overflow(value: i128, ty_pretty: &str) = E0001,
        "Constant expression evaluates to {value}, which overflows `{ty_pretty}`",
        hint = "Widen the declared type, or split the expression so each \
                intermediate value fits."
    );

    // An allocation whose constant element count is negative. The count is
    // widened to `i64` and read as an unsigned byte count, so a negative one
    // addresses the far end of the address space rather than an empty buffer.
    def_error!(
        allocation_count_negative(count: i128) = E0762,
        "Allocation count is negative, so no buffer of {count} elements can exist",
        label = "negative element count",
        hint = "A count is a number of elements, so it cannot be below zero. Clamp \
                it, or check the value before allocating."
    );

    // A non-negative constant count whose byte total `header + count *
    // sizeof(elem)` leaves `u64` wraps: the buffer is sized for the wrapped
    // total while the header records the full count, so writes past the wrap
    // run outside the allocation.
    def_error!(
        allocation_count_overflows(count: i128, elem_pretty: &str, elem_size: u64) = E0762,
        "Allocation is too large: {count} elements of `{elem_pretty}` ({elem_size} bytes each) \
         exceed the addressable size",
        label = "too many bytes for this count",
        hint = "Allocate fewer elements, or split the buffer into several \
                allocations."
    );
}
