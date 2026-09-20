//! Bounds-checking diagnostics — provable out-of-range / negative /
//! unprovable index access, plus const-folded integer overflow and the
//! allocation counts no buffer can be sized for.

use axle_ast::Span;

use crate::error::diag::def_error;
use crate::error::{ErrorCode, SemanticError};

impl SemanticError {
    def_error!(
        index_out_of_bounds(lo: i128, hi: i128, len: u64) = E0293,
        "Index out of bounds: range [{lo}..{hi}[ exceeds array length {len}"
    );

    /// Index proven negative.
    pub fn index_negative(span: Span) -> Self {
        Self::new(ErrorCode::E0294, "Array index is negative", span)
    }

    def_error!(
        const_int_overflow(value: i128, ty_pretty: &str) = E0001,
        "Constant expression evaluates to {value} which overflows type {ty_pretty}",
        hint = "Widen the declared type, or split the expression so each \
                intermediate value fits."
    );

    // An allocation whose constant element count is negative. The count is
    // widened to `i64` and read as an unsigned byte count, so a negative one
    // addresses the far end of the address space rather than an empty buffer.
    def_error!(
        allocation_count_negative(count: i128) = E0762,
        "Allocation count is negative: a buffer of {count} elements cannot exist",
        hint = "A count is an element count, so it is never below zero. Clamp \
                it, or check the value before allocating."
    );

    // An allocation whose constant count is non-negative but whose byte total
    // — `header + count * sizeof(elem)` — leaves `u64`. The product wraps, so
    // the buffer is sized for the wrapped total while its header records the
    // full count, and every indexed write past the wrap runs outside the
    // allocation.
    def_error!(
        allocation_count_overflows(count: i128, elem_pretty: &str, elem_size: u64) = E0762,
        "Allocation is too large: {count} elements of {elem_pretty} ({elem_size} bytes each) \
         exceed the addressable size",
        hint = "Allocate fewer elements, or split the buffer into several \
                allocations."
    );
}
