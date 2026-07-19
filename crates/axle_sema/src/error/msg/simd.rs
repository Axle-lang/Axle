//! SIMD vector method dispatch diagnostics — E0714 … E0718.
//!
//! Every factory mints a `SemanticError` with the legacy `Exxxx`
//! code in the user-facing string so the dispatcher emitting them
//! (`hir_builder/expr/dispatch/calls/vector_builtins.rs`) stays a
//! thin caller — no inline `format!` strings.

use crate::error::diag::def_error;
use crate::error::{ErrorCode, SemanticError};
use axle_ast::Span;

impl SemanticError {
    def_error!(
        vector_method_unknown(vec_type: &str, method: &str) = E0714,
        "Vector type `{vec_type}` has no method `{method}`"
    );

    def_error!(
        vector_op_needs_instance_receiver(vec_type: &str, method: &str) = E0714,
        "`{method}` operates on a vector value, not the `{vec_type}` type",
        hint = "Call it on the vector value: `v.{method}(…)` instead of `{vec_type}.{method}(v, …)`.",
    );

    def_error!(
        vector_op_needs_type_receiver(vec_type: &str, method: &str) = E0714,
        "`{method}` constructs a `{vec_type}` value; call it on the type, not on a value",
        hint = "Use the type form: `{vec_type}.{method}(…)`.",
    );

    def_error!(
        vector_method_arity(vec_type: &str, method: &str, expected: usize, got: usize) = E0715,
        "`{vec_type}.{method}` expects {expected} argument(s), got {got}"
    );

    def_error!(
        vector_method_arg_type(vec_type: &str, method: &str, expected: &str, got: &str) = E0716,
        "`{vec_type}.{method}` expects {expected}, got {got}"
    );

    def_error!(
        vector_literal_lane_mismatch(vec_type: &str, expected: u32, got: usize) = E0717,
        "Literal-list constructor for `{vec_type}` expects {expected} lane(s), got {got}"
    );

    def_error!(
        vector_lane_index_out_of_range(vec_type: &str, idx: i64, lanes: u32) = E0716,
        "Lane index {idx} is out of range for `{vec_type}` (valid lanes: 0..{lanes})",
        hint = "Lane indices are 0-based; use a literal in `[0, lanes)`.",
    );

    def_error!(
        vector_lane_index_not_const(vec_type: &str) = E0716,
        "Lane index for `{vec_type}` must be a compile-time constant",
        hint = "Write a literal like `v[2]` / `v.lane(2)`; dynamic lane access is not supported.",
    );

    def_error!(
        vector_shuffle_index_not_const(vec_type: &str) = E0716,
        "Shuffle index array for `{vec_type}` must contain compile-time constants",
        hint = "A `shufflevector` mask is fixed at compile time; every entry must be an integer literal.",
    );

    /// E0716 — A shuffle index array contains a value outside `[0, 2 * lanes)`.
    pub fn vector_shuffle_index_out_of_range(
        vec_type: &str,
        idx: i64,
        lanes: u32,
        span: Span,
    ) -> Self {
        Self::with_hint(
            ErrorCode::E0716,
            format!(
                "Shuffle index {idx} is out of range for `{vec_type}` \
                 (valid indices: 0..{})",
                2 * lanes
            ),
            span,
            format!(
                "Each entry in the shuffle index array must be in [0, {}). \
                 Use a literal in-range value.",
                2 * lanes
            ),
        )
    }

    def_error!(
        movemask_lanes_exceed_i32(vec_type: &str, lanes: u32) = E0727,
        "`{vec_type}.movemask` packs one bit per lane into an `i32`, \
         but `{vec_type}` has {lanes} lanes (> 32)",
        hint = "Use a vector type with at most 32 lanes for `movemask`.",
    );

    def_error!(
        vectorize_width_unsupported(width: u32, max: u32) = E0292,
        "`@vectorize(width: {width})` exceeds the target's maximum lane \
         count (max {max})",
        hint = "Drop the explicit width to let LLVM pick a supported \
                lane count, lower the width to one the target executes, \
                or pass `--target` for a triple whose feature set covers \
                the requested width."
    );

    /// E0718 — FMA / float-only op invoked on an integer-lane vector.
    pub fn vector_op_requires_float(vec_type: &str, op: &str, span: Span) -> Self {
        Self::with_hint(
            ErrorCode::E0718,
            format!("`{vec_type}.{op}` requires a floating-point lane type (f32 / f64)"),
            span,
            "Use the matching scalar arithmetic on integer-lane vectors instead.",
        )
    }

    /// E0718 — an integer-only op (`movemask`) invoked on a float-lane
    /// vector. A float lane carries no integer MSB to pack, so the sign
    /// bit has no direct representation for the mask.
    pub fn vector_op_requires_integer(vec_type: &str, op: &str, span: Span) -> Self {
        Self::with_hint(
            ErrorCode::E0718,
            format!("`{vec_type}.{op}` requires an integer lane type (i8 / i16 / i32 / i64)"),
            span,
            "Compare the float vector first (`a.eq(b)` yields an integer mask), then pack that.",
        )
    }
}
