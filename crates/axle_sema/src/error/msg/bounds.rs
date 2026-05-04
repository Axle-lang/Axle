//! Bounds-checking diagnostics — provable out-of-range / negative /
//! unprovable index access, plus const-folded integer overflow.

use crate::error::diag::def_error;
use crate::error::{ErrorCode, SemanticError};
use axle_ast::Span;

impl SemanticError {
    def_error!(
        index_out_of_bounds(lo: i64, hi: i64, len: u64) = E0293,
        "Index out of bounds: range [{lo}..{hi}[ exceeds array length {len}"
    );

    /// Index proven negative.
    pub fn index_negative(span: Span) -> Self {
        Self::new(ErrorCode::E0294, "Array index is negative", span)
    }

    def_error!(
        index_unprovable(len: u64) = E0295,
        "Cannot prove index is in bounds for array of length {len}",
        hint = "Wrap the access in `if (i >= 0 && i < {len}) {{ … }}` so sema can prove the bound."
    );

    def_error!(
        const_int_overflow(value: i64, ty_pretty: &str) = E0001,
        "Constant expression evaluates to {value} which overflows type {ty_pretty}",
        hint = "Widen the declared type, or split the expression so each \
                intermediate value fits."
    );
}
