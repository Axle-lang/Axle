//! Bounds-checking diagnostics — provable out-of-range / negative /
//! unprovable index access, plus const-folded integer overflow.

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
}
