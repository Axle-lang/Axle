//! SIMD vector method dispatch diagnostics — E0714 … E0718.
//!
//! Every factory mints a `SemanticError` with the `Exxxx`
//! code in the user-facing string so the dispatcher emitting them
//! (`hir_builder/expr/dispatch/calls/intrinsics/vector_builtins/`) stays a
//! thin caller — no inline `format!` strings.

use axle_diagnostics::Span;

use crate::error::diag::def_error;
use crate::error::{ErrorCode, SemanticError};

use super::access::counted_arguments;

impl SemanticError {
    def_error!(
        vector_method_unknown(vec_type: &str, method: &str) = E0714,
        "Vector type `{vec_type}` has no method `{method}`",
        label = "not a method of `{vec_type}`",
        hint = "Call one of the methods the vector type declares, such as `sum()`, `max()` or `shuffle(...)`."
    );

    def_error!(
        vector_op_needs_instance_receiver(vec_type: &str, method: &str) = E0714,
        "`{method}` operates on a vector value, not the `{vec_type}` type",
        hint = "Call it on the vector value: `v.{method}(…)` instead of `{vec_type}::{method}(v, …)`.",
    );

    def_error!(
        vector_op_needs_type_receiver(vec_type: &str, method: &str) = E0714,
        "`{method}` constructs a `{vec_type}` value; call it on the type, not on a value",
        hint = "Write `{vec_type}::{method}(…)`.",
    );

    /// E0715: a vector method called with the wrong number of arguments.
    pub fn vector_method_arity(
        vec_type: &str,
        method: &str,
        expected: usize,
        got: usize,
        span: Span,
    ) -> Self {
        let expected = counted_arguments(expected);
        Self::new(
            ErrorCode::E0715,
            format!("`{vec_type}.{method}` takes {expected}, but this call passes {got}"),
            span,
        )
        .with_primary_label(format!("{} here", counted_arguments(got)))
        .with_hint(format!("Pass exactly {expected}."))
    }

    def_error!(
        vector_method_arg_type(vec_type: &str, method: &str, expected: &str, got: &str) = E0716,
        "`{vec_type}.{method}` expects {expected}, but this argument is {got}",
        label = "this argument is {got}",
        hint = "Pass a value of type {expected} to `{vec_type}.{method}`."
    );

    def_error!(
        vector_literal_lane_mismatch(vec_type: &str, expected: u32, got: usize) = E0717,
        "The list for `{vec_type}` has {got} values, but the type has {expected} lanes",
        label = "{got} values here",
        hint = "Write exactly {expected} values in the list, or use `{vec_type}::splat(x)` to repeat one value in every lane."
    );

    def_error!(
        vector_lane_index_out_of_range(vec_type: &str, idx: i128, lanes: u32) = E0716,
        "Lane index {idx} is out of range for `{vec_type}` (valid lanes: 0..{lanes})",
        hint = "Write a lane from 0 up to, not including, {lanes}.",
    );

    def_error!(
        vector_lane_index_not_const(vec_type: &str) = E0716,
        "The lane index of `{vec_type}` must be a compile-time constant",
        label = "not a constant",
        hint = "Write the lane as a literal, such as `v[2]` or `v.lane(2)`. Lanes cannot be chosen at run time.",
    );

    def_error!(
        vector_shuffle_index_not_const(vec_type: &str) = E0716,
        "Every shuffle index for `{vec_type}` must be a compile-time constant",
        label = "not a constant",
        hint = "Write each index as an integer literal. A shuffle mask is fixed at compile time.",
    );

    def_error!(
        vector_shuffle_index_out_of_range(vec_type: &str, idx: i128, bound: u32) = E0716,
        "Shuffle index {idx} is out of range for `{vec_type}` (valid indices: 0..{bound})",
        hint = "Each index picks a lane: the receiver's first, then the second \
                vector's when `shuffle(b, indices)` names one.",
    );

    def_error!(
        vector_shuffle_result_shape(vec_type: &str, count: usize, result: &str) = E0716,
        "Shuffling `{vec_type}` with {count} indices gives `{result}`, which is not a vector type",
        hint = "A vector is 64, 128, 256 or 512 bits wide; pick an index count that fits.",
    );

    def_error!(
        vector_convert_lane_count(
            to: &str,
            method: &str,
            from: &str,
            from_lanes: u32,
            to_lanes: u32
        ) = E0716,
        "`{to}::{method}` keeps the lane count, but `{from}` has {from_lanes} lanes \
         and `{to}` has {to_lanes}",
        hint = "Split or join the vector with `shuffle` first.",
    );

    def_error!(
        vector_saturate_not_narrowing(to: &str, from: &str) = E0716,
        "`{to}::saturate` narrows lanes, but `{from}` lanes are no wider than `{to}` lanes",
        hint = "Use `{to}::convert(v)` to widen lanes or change their signedness.",
    );

    def_error!(
        vector_reinterpret_width(to: &str, from: &str, from_bits: u32, to_bits: u32) = E0716,
        "`{to}::reinterpret` keeps every bit, but `{from}` is {from_bits} bits wide and `{to}` is {to_bits}",
        hint = "Reinterpret into a vector type of {from_bits} bits in total.",
    );

    def_error!(
        vector_lane_op_requires_integer(vec_type: &str, op: &str) = E0718,
        "`{vec_type}.{op}` works on integer lanes, not float lanes",
        hint = "Use an integer vector type, such as `i32x8`, for `{op}`.",
    );

    def_error!(
        vector_op_requires_signed(vec_type: &str, op: &str) = E0718,
        "`{vec_type}.{op}` works on signed integer lanes",
        hint = "Use a vector of signed lanes, such as `i32x8`, for `{op}`.",
    );

    def_error!(
        vector_dot_pairs_lanes(vec_type: &str) = E0718,
        "`{vec_type}.dotPairs` works on signed integer lanes of 8, 16 or 32 bits",
        hint = "Each pair sum takes a lane twice as wide, and no lane is wider than 64 bits.",
    );

    def_error!(
        vectorize_on_iteration_protocol() = E0292,
        "`@vectorize` cannot apply to a `for … of` over an iteration protocol: \
         the loop is a `while` over the iterable's own method calls",
        hint = "Drop the annotation, or iterate a counted loop \
                (`for (i of 0..n) {{ … }}`) over the data the vector loop \
                should cover."
    );

    def_error!(
        vectorize_width_unsupported(width: u32, max: u32) = E0292,
        "`@vectorize(width: {width})` asks for more lanes than the target of \
         this build can execute (at most {max})",
        hint = "Drop the explicit width to let the compiler pick a supported \
                lane count, lower it to {max} or fewer, or build for a \
                target (`--target-cpu`, `--target-features`) with wider \
                vector registers."
    );

    /// E0718 — FMA / float-only op invoked on an integer-lane vector.
    pub fn vector_op_requires_float(vec_type: &str, op: &str, span: Span) -> Self {
        Self::new(
            ErrorCode::E0718,
            format!("`{vec_type}.{op}` requires a floating-point lane type (f32 / f64)"),
            span,
        )
        .with_hint("Use the matching scalar arithmetic on integer-lane vectors instead.")
    }

    /// E0718 — an integer-only op (`movemask`) invoked on a float-lane
    /// vector. A float lane carries no integer MSB to pack, so the sign
    /// bit has no direct representation for the mask.
    pub fn vector_op_requires_integer(vec_type: &str, op: &str, span: Span) -> Self {
        Self::new(
            ErrorCode::E0718,
            format!("`{vec_type}.{op}` requires an integer lane type (i8 / i16 / i32 / i64)"),
            span,
        )
        .with_hint(
            "Compare the float vector first (`a.eq(b)` yields an integer mask), then pack that.",
        )
    }
}
