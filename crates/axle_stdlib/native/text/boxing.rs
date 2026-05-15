//! `std/boxing` — Boxing wrappers as static utility
//! classes. Methods key off the class name but don't touch
//! instance state; the synthesised zero-arg ctor allocates an
//! inert handle so the `(new Class()).method(args)` desugaring
//! works.
//!
//! Throwing `parseX` variants return the value directly per the
//! `(args..., err) -> T` ABI — `err` stays as a trailing param
//! for binary compat but is unused; exception propagation flows
//! through `AxleException::raise` → process-wide global.

#![allow(clippy::not_unsafe_ptr_arg_deref)]

use axle_runtime::marshal::{AxleException, AxleString};
use axle_stdlib_macros::axle_native;

// --- Integer ----------------------------------------------------------------

#[axle_native]
fn __axle_stdlib_boxing_Integer_new() -> i64 {
    0
}

#[axle_native]
fn __axle_stdlib_boxing_Integer_parseInt(
    _self: i64,
    s: AxleString,
    _err: *mut AxleException,
) -> i32 {
    match s.as_str().trim().parse::<i32>() {
        Ok(v) => v,
        Err(_) => {
            AxleException::parse_exception(&format!("Integer.parseInt({:?})", s.as_str()));
            0
        }
    }
}

#[axle_native]
fn __axle_stdlib_boxing_Integer_parseIntBase(
    _self: i64,
    s: AxleString,
    base: i32,
    _err: *mut AxleException,
) -> i32 {
    if !(2..=36).contains(&base) {
        AxleException::parse_exception(&format!(
            "Integer.parseIntBase: base {} out of [2, 36]",
            base
        ));
        return 0;
    }
    match i32::from_str_radix(s.as_str().trim(), base as u32) {
        Ok(v) => v,
        Err(_) => {
            AxleException::parse_exception(&format!(
                "Integer.parseIntBase({:?}, {})",
                s.as_str(),
                base
            ));
            0
        }
    }
}

#[axle_native]
fn __axle_stdlib_boxing_Integer_toString(_self: i64, v: i32) -> AxleString {
    AxleString::from_rust(v.to_string())
}

#[axle_native]
fn __axle_stdlib_boxing_Integer_toBinaryString(_self: i64, v: i32) -> AxleString {
    AxleString::from_rust(format!("{:b}", v as u32))
}

#[axle_native]
fn __axle_stdlib_boxing_Integer_toHexString(_self: i64, v: i32) -> AxleString {
    AxleString::from_rust(format!("{:x}", v as u32))
}

#[axle_native]
fn __axle_stdlib_boxing_Integer_toOctalString(_self: i64, v: i32) -> AxleString {
    AxleString::from_rust(format!("{:o}", v as u32))
}

#[axle_native]
fn __axle_stdlib_boxing_Integer_minValue(_self: i64) -> i32 {
    i32::MIN
}

#[axle_native]
fn __axle_stdlib_boxing_Integer_maxValue(_self: i64) -> i32 {
    i32::MAX
}

// --- Long -------------------------------------------------------------------

#[axle_native]
fn __axle_stdlib_boxing_Long_new() -> i64 {
    0
}

#[axle_native]
fn __axle_stdlib_boxing_Long_parseLong(_self: i64, s: AxleString, _err: *mut AxleException) -> i64 {
    match s.as_str().trim().parse::<i64>() {
        Ok(v) => v,
        Err(_) => {
            AxleException::parse_exception(&format!("Long.parseLong({:?})", s.as_str()));
            0
        }
    }
}

#[axle_native]
fn __axle_stdlib_boxing_Long_parseLongBase(
    _self: i64,
    s: AxleString,
    base: i32,
    _err: *mut AxleException,
) -> i64 {
    if !(2..=36).contains(&base) {
        AxleException::parse_exception(&format!(
            "Long.parseLongBase: base {} out of [2, 36]",
            base
        ));
        return 0;
    }
    match i64::from_str_radix(s.as_str().trim(), base as u32) {
        Ok(v) => v,
        Err(_) => {
            AxleException::parse_exception(&format!(
                "Long.parseLongBase({:?}, {})",
                s.as_str(),
                base
            ));
            0
        }
    }
}

#[axle_native]
fn __axle_stdlib_boxing_Long_toString(_self: i64, v: i64) -> AxleString {
    AxleString::from_rust(v.to_string())
}

#[axle_native]
fn __axle_stdlib_boxing_Long_toBinaryString(_self: i64, v: i64) -> AxleString {
    AxleString::from_rust(format!("{:b}", v as u64))
}

#[axle_native]
fn __axle_stdlib_boxing_Long_toHexString(_self: i64, v: i64) -> AxleString {
    AxleString::from_rust(format!("{:x}", v as u64))
}

#[axle_native]
fn __axle_stdlib_boxing_Long_minValue(_self: i64) -> i64 {
    i64::MIN
}

#[axle_native]
fn __axle_stdlib_boxing_Long_maxValue(_self: i64) -> i64 {
    i64::MAX
}

// --- Double -----------------------------------------------------------------

#[axle_native]
fn __axle_stdlib_boxing_Double_new() -> i64 {
    0
}

#[axle_native]
fn __axle_stdlib_boxing_Double_parseDouble(
    _self: i64,
    s: AxleString,
    _err: *mut AxleException,
) -> f64 {
    match s.as_str().trim().parse::<f64>() {
        Ok(v) => v,
        Err(_) => {
            AxleException::parse_exception(&format!("Double.parseDouble({:?})", s.as_str()));
            0.0
        }
    }
}

#[axle_native]
fn __axle_stdlib_boxing_Double_toString(_self: i64, v: f64) -> AxleString {
    AxleString::from_rust(v.to_string())
}

#[axle_native]
fn __axle_stdlib_boxing_Double_isNaN(_self: i64, v: f64) -> bool {
    v.is_nan()
}

#[axle_native]
fn __axle_stdlib_boxing_Double_isInfinite(_self: i64, v: f64) -> bool {
    v.is_infinite()
}

#[axle_native]
fn __axle_stdlib_boxing_Double_isFinite(_self: i64, v: f64) -> bool {
    v.is_finite()
}

#[axle_native]
fn __axle_stdlib_boxing_Double_minValue(_self: i64) -> f64 {
    f64::MIN_POSITIVE
}

#[axle_native]
fn __axle_stdlib_boxing_Double_maxValue(_self: i64) -> f64 {
    f64::MAX
}

#[axle_native]
fn __axle_stdlib_boxing_Double_positiveInfinity(_self: i64) -> f64 {
    f64::INFINITY
}

#[axle_native]
fn __axle_stdlib_boxing_Double_negativeInfinity(_self: i64) -> f64 {
    f64::NEG_INFINITY
}

#[axle_native]
fn __axle_stdlib_boxing_Double_notANumber(_self: i64) -> f64 {
    f64::NAN
}

// --- Boolean ----------------------------------------------------------------

#[axle_native]
fn __axle_stdlib_boxing_Boolean_new() -> i64 {
    0
}

#[axle_native]
fn __axle_stdlib_boxing_Boolean_parseBool(
    _self: i64,
    s: AxleString,
    _err: *mut AxleException,
) -> bool {
    match s.as_str().trim().to_ascii_lowercase().as_str() {
        "true" => true,
        "false" => false,
        _ => {
            AxleException::parse_exception(&format!("Boolean.parseBool({:?})", s.as_str()));
            false
        }
    }
}

#[axle_native]
fn __axle_stdlib_boxing_Boolean_toString(_self: i64, v: bool) -> AxleString {
    AxleString::from_rust(if v { "true".into() } else { "false".into() })
}
