//! `std/math` — numeric utility FFI exports.
//!
//! Pairs with `axle/math.axle`. Every fn is a thin wrapper around
//! Rust's `f64`/`i32`/`i64` intrinsics. No state, no allocation,
//! no exceptions: math errors follow IEEE 754 (NaN / ±∞).

use axle_hir::stdlib_metadata::exception_class_name;
use axle_runtime::marshal::raise;
use axle_stdlib_macros::axle_native;

// ─── Constants ──────────────────────────────────────────────

#[axle_native]
fn __axle_stdlib_math_pi() -> f64 {
    std::f64::consts::PI
}

#[axle_native]
fn __axle_stdlib_math_e() -> f64 {
    std::f64::consts::E
}

#[axle_native]
fn __axle_stdlib_math_tau() -> f64 {
    std::f64::consts::TAU
}

// ─── Absolute value ─────────────────────────────────────────

/// Wrapping absolute value — `absI32(i32::MIN)` returns `i32::MIN`
/// (IEEE-style: no exception, wraps). Use `absExactI32` for a
/// checked variant that raises `ArithmeticException` on overflow.
#[axle_native]
fn __axle_stdlib_math_absI32(x: i32) -> i32 {
    x.wrapping_abs()
}

/// Checked absolute value — raises `ArithmeticException` when
/// `x == i32::MIN` (whose mathematical abs overflows i32).
#[axle_native]
fn __axle_stdlib_math_absExactI32(x: i32) -> i32 {
    if x == i32::MIN {
        raise(
            exception_class_name::ARITHMETIC,
            "abs(i32::MIN) overflows i32",
        );
        return 0;
    }
    x.abs()
}

#[axle_native]
fn __axle_stdlib_math_absI64(x: i64) -> i64 {
    x.wrapping_abs()
}

#[axle_native]
fn __axle_stdlib_math_absF32(x: f32) -> f32 {
    x.abs()
}

#[axle_native]
fn __axle_stdlib_math_absF64(x: f64) -> f64 {
    x.abs()
}

// ─── Min / max ──────────────────────────────────────────────

#[axle_native]
fn __axle_stdlib_math_minI32(a: i32, b: i32) -> i32 {
    a.min(b)
}

#[axle_native]
fn __axle_stdlib_math_maxI32(a: i32, b: i32) -> i32 {
    a.max(b)
}

#[axle_native]
fn __axle_stdlib_math_minI64(a: i64, b: i64) -> i64 {
    a.min(b)
}

#[axle_native]
fn __axle_stdlib_math_maxI64(a: i64, b: i64) -> i64 {
    a.max(b)
}

#[axle_native]
fn __axle_stdlib_math_minF64(a: f64, b: f64) -> f64 {
    a.min(b)
}

#[axle_native]
fn __axle_stdlib_math_maxF64(a: f64, b: f64) -> f64 {
    a.max(b)
}

// ─── Power / roots / exp / log ──────────────────────────────

#[axle_native]
fn __axle_stdlib_math_pow(base: f64, exp: f64) -> f64 {
    base.powf(exp)
}

#[axle_native]
fn __axle_stdlib_math_sqrt(x: f64) -> f64 {
    x.sqrt()
}

#[axle_native]
fn __axle_stdlib_math_cbrt(x: f64) -> f64 {
    x.cbrt()
}

#[axle_native]
fn __axle_stdlib_math_exp(x: f64) -> f64 {
    x.exp()
}

#[axle_native]
fn __axle_stdlib_math_ln(x: f64) -> f64 {
    x.ln()
}

#[axle_native]
fn __axle_stdlib_math_log2(x: f64) -> f64 {
    x.log2()
}

#[axle_native]
fn __axle_stdlib_math_log10(x: f64) -> f64 {
    x.log10()
}

#[axle_native]
fn __axle_stdlib_math_hypot(x: f64, y: f64) -> f64 {
    x.hypot(y)
}

// ─── Trigonometry ───────────────────────────────────────────

#[axle_native]
fn __axle_stdlib_math_sin(x: f64) -> f64 {
    x.sin()
}

#[axle_native]
fn __axle_stdlib_math_cos(x: f64) -> f64 {
    x.cos()
}

#[axle_native]
fn __axle_stdlib_math_tan(x: f64) -> f64 {
    x.tan()
}

#[axle_native]
fn __axle_stdlib_math_asin(x: f64) -> f64 {
    x.asin()
}

#[axle_native]
fn __axle_stdlib_math_acos(x: f64) -> f64 {
    x.acos()
}

#[axle_native]
fn __axle_stdlib_math_atan(x: f64) -> f64 {
    x.atan()
}

#[axle_native]
fn __axle_stdlib_math_atan2(y: f64, x: f64) -> f64 {
    y.atan2(x)
}

// ─── Hyperbolic ─────────────────────────────────────────────

#[axle_native]
fn __axle_stdlib_math_sinh(x: f64) -> f64 {
    x.sinh()
}

#[axle_native]
fn __axle_stdlib_math_cosh(x: f64) -> f64 {
    x.cosh()
}

#[axle_native]
fn __axle_stdlib_math_tanh(x: f64) -> f64 {
    x.tanh()
}

// ─── Rounding ───────────────────────────────────────────────

#[axle_native]
fn __axle_stdlib_math_floor(x: f64) -> f64 {
    x.floor()
}

#[axle_native]
fn __axle_stdlib_math_ceil(x: f64) -> f64 {
    x.ceil()
}

#[axle_native]
fn __axle_stdlib_math_round(x: f64) -> i64 {
    x.round() as i64
}

#[axle_native]
fn __axle_stdlib_math_trunc(x: f64) -> f64 {
    x.trunc()
}

// ─── Sign / classification ──────────────────────────────────

#[axle_native]
fn __axle_stdlib_math_sign(x: f64) -> f64 {
    if x.is_nan() {
        f64::NAN
    } else if x > 0.0 {
        1.0
    } else if x < 0.0 {
        -1.0
    } else {
        0.0
    }
}

#[axle_native]
fn __axle_stdlib_math_isNaN(x: f64) -> bool {
    x.is_nan()
}

#[axle_native]
fn __axle_stdlib_math_isInfinite(x: f64) -> bool {
    x.is_infinite()
}

#[axle_native]
fn __axle_stdlib_math_isFinite(x: f64) -> bool {
    x.is_finite()
}

// ─── Math static-utility class — conventional facade ──────────
//
// Methods route through the same intrinsics as the free fns —
// no separate state to keep in sync. `_self` is the inert
// handle from the synthesised zero-arg ctor.

#[axle_native]
fn __axle_stdlib_math_Math_new() -> i64 {
    0
}

#[axle_native]
fn __axle_stdlib_math_Math_pi(_self: i64) -> f64 {
    __axle_stdlib_math_pi()
}

#[axle_native]
fn __axle_stdlib_math_Math_e(_self: i64) -> f64 {
    __axle_stdlib_math_e()
}

#[axle_native]
fn __axle_stdlib_math_Math_tau(_self: i64) -> f64 {
    __axle_stdlib_math_tau()
}

#[axle_native]
fn __axle_stdlib_math_Math_absI32(_self: i64, x: i32) -> i32 {
    __axle_stdlib_math_absI32(x)
}

#[axle_native]
fn __axle_stdlib_math_Math_absExactI32(_self: i64, x: i32) -> i32 {
    __axle_stdlib_math_absExactI32(x)
}

#[axle_native]
fn __axle_stdlib_math_Math_absI64(_self: i64, x: i64) -> i64 {
    __axle_stdlib_math_absI64(x)
}

#[axle_native]
fn __axle_stdlib_math_Math_absF32(_self: i64, x: f32) -> f32 {
    __axle_stdlib_math_absF32(x)
}

#[axle_native]
fn __axle_stdlib_math_Math_absF64(_self: i64, x: f64) -> f64 {
    __axle_stdlib_math_absF64(x)
}

#[axle_native]
fn __axle_stdlib_math_Math_minI32(_self: i64, a: i32, b: i32) -> i32 {
    __axle_stdlib_math_minI32(a, b)
}

#[axle_native]
fn __axle_stdlib_math_Math_maxI32(_self: i64, a: i32, b: i32) -> i32 {
    __axle_stdlib_math_maxI32(a, b)
}

#[axle_native]
fn __axle_stdlib_math_Math_minI64(_self: i64, a: i64, b: i64) -> i64 {
    __axle_stdlib_math_minI64(a, b)
}

#[axle_native]
fn __axle_stdlib_math_Math_maxI64(_self: i64, a: i64, b: i64) -> i64 {
    __axle_stdlib_math_maxI64(a, b)
}

#[axle_native]
fn __axle_stdlib_math_Math_minF64(_self: i64, a: f64, b: f64) -> f64 {
    __axle_stdlib_math_minF64(a, b)
}

#[axle_native]
fn __axle_stdlib_math_Math_maxF64(_self: i64, a: f64, b: f64) -> f64 {
    __axle_stdlib_math_maxF64(a, b)
}

#[axle_native]
fn __axle_stdlib_math_Math_pow(_self: i64, base: f64, exp: f64) -> f64 {
    __axle_stdlib_math_pow(base, exp)
}

#[axle_native]
fn __axle_stdlib_math_Math_sqrt(_self: i64, x: f64) -> f64 {
    __axle_stdlib_math_sqrt(x)
}

#[axle_native]
fn __axle_stdlib_math_Math_cbrt(_self: i64, x: f64) -> f64 {
    __axle_stdlib_math_cbrt(x)
}

#[axle_native]
fn __axle_stdlib_math_Math_exp(_self: i64, x: f64) -> f64 {
    __axle_stdlib_math_exp(x)
}

#[axle_native]
fn __axle_stdlib_math_Math_ln(_self: i64, x: f64) -> f64 {
    __axle_stdlib_math_ln(x)
}

#[axle_native]
fn __axle_stdlib_math_Math_log2(_self: i64, x: f64) -> f64 {
    __axle_stdlib_math_log2(x)
}

#[axle_native]
fn __axle_stdlib_math_Math_log10(_self: i64, x: f64) -> f64 {
    __axle_stdlib_math_log10(x)
}

#[axle_native]
fn __axle_stdlib_math_Math_hypot(_self: i64, x: f64, y: f64) -> f64 {
    __axle_stdlib_math_hypot(x, y)
}

#[axle_native]
fn __axle_stdlib_math_Math_sin(_self: i64, x: f64) -> f64 {
    __axle_stdlib_math_sin(x)
}

#[axle_native]
fn __axle_stdlib_math_Math_cos(_self: i64, x: f64) -> f64 {
    __axle_stdlib_math_cos(x)
}

#[axle_native]
fn __axle_stdlib_math_Math_tan(_self: i64, x: f64) -> f64 {
    __axle_stdlib_math_tan(x)
}

#[axle_native]
fn __axle_stdlib_math_Math_asin(_self: i64, x: f64) -> f64 {
    __axle_stdlib_math_asin(x)
}

#[axle_native]
fn __axle_stdlib_math_Math_acos(_self: i64, x: f64) -> f64 {
    __axle_stdlib_math_acos(x)
}

#[axle_native]
fn __axle_stdlib_math_Math_atan(_self: i64, x: f64) -> f64 {
    __axle_stdlib_math_atan(x)
}

#[axle_native]
fn __axle_stdlib_math_Math_atan2(_self: i64, y: f64, x: f64) -> f64 {
    __axle_stdlib_math_atan2(y, x)
}

#[axle_native]
fn __axle_stdlib_math_Math_sinh(_self: i64, x: f64) -> f64 {
    __axle_stdlib_math_sinh(x)
}

#[axle_native]
fn __axle_stdlib_math_Math_cosh(_self: i64, x: f64) -> f64 {
    __axle_stdlib_math_cosh(x)
}

#[axle_native]
fn __axle_stdlib_math_Math_tanh(_self: i64, x: f64) -> f64 {
    __axle_stdlib_math_tanh(x)
}

#[axle_native]
fn __axle_stdlib_math_Math_floor(_self: i64, x: f64) -> f64 {
    __axle_stdlib_math_floor(x)
}

#[axle_native]
fn __axle_stdlib_math_Math_ceil(_self: i64, x: f64) -> f64 {
    __axle_stdlib_math_ceil(x)
}

#[axle_native]
fn __axle_stdlib_math_Math_round(_self: i64, x: f64) -> i64 {
    __axle_stdlib_math_round(x)
}

#[axle_native]
fn __axle_stdlib_math_Math_trunc(_self: i64, x: f64) -> f64 {
    __axle_stdlib_math_trunc(x)
}

#[axle_native]
fn __axle_stdlib_math_Math_sign(_self: i64, x: f64) -> f64 {
    __axle_stdlib_math_sign(x)
}

#[axle_native]
fn __axle_stdlib_math_Math_isNaN(_self: i64, x: f64) -> bool {
    __axle_stdlib_math_isNaN(x)
}

#[axle_native]
fn __axle_stdlib_math_Math_isInfinite(_self: i64, x: f64) -> bool {
    __axle_stdlib_math_isInfinite(x)
}

#[axle_native]
fn __axle_stdlib_math_Math_isFinite(_self: i64, x: f64) -> bool {
    __axle_stdlib_math_isFinite(x)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pi_within_tolerance() {
        let p = __axle_stdlib_math_pi();
        assert!((p - std::f64::consts::PI).abs() < 1e-7);
    }

    #[test]
    fn sqrt_of_known_squares() {
        assert!((__axle_stdlib_math_sqrt(4.0) - 2.0).abs() < 1e-12);
        assert!((__axle_stdlib_math_sqrt(2.0) - std::f64::consts::SQRT_2).abs() < 1e-12);
    }

    #[test]
    fn min_max_round_trip() {
        assert_eq!(__axle_stdlib_math_minI32(3, 5), 3);
        assert_eq!(__axle_stdlib_math_maxI32(3, 5), 5);
        assert_eq!(__axle_stdlib_math_minI64(-1, 1), -1);
    }

    #[test]
    fn sign_handles_nan_and_zero() {
        assert!(__axle_stdlib_math_sign(f64::NAN).is_nan());
        assert_eq!(__axle_stdlib_math_sign(0.0), 0.0);
        assert_eq!(__axle_stdlib_math_sign(-3.0), -1.0);
        assert_eq!(__axle_stdlib_math_sign(7.5), 1.0);
    }

    #[test]
    fn classification_predicates() {
        assert!(__axle_stdlib_math_isNaN(f64::NAN));
        assert!(__axle_stdlib_math_isInfinite(f64::INFINITY));
        assert!(__axle_stdlib_math_isFinite(1.0));
        assert!(!__axle_stdlib_math_isFinite(f64::NAN));
    }

    #[test]
    fn abs_of_min_int_does_not_panic() {
        // wrapping_abs avoids the i32::MIN overflow panic.
        let _ = __axle_stdlib_math_absI32(i32::MIN);
        let _ = __axle_stdlib_math_absI64(i64::MIN);
    }
}
