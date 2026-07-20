//! `std/json` — float stringification.
//!
//! `jsonValidate` and the integer/bool/null/escape helpers are pure
//! Axle (`axle/text/json.axle`, recursive-descent over byte indexing,
//! no allocation). Only IEEE-754 float formatting stays native.

use axle_runtime::marshal::AxleString;
use axle_stdlib_macros::axle_native;

// ─── Float stringification ──────────────────────────────────

#[axle_native]
fn __axle_stdlib_json_jsonF64ToString(v: f64) -> AxleString {
    if v.is_nan() || v.is_infinite() {
        return AxleString::from_rust("null".to_string());
    }
    AxleString::from_rust(v.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn f64_inf_and_nan_become_null() {
        assert_eq!(
            __axle_stdlib_json_jsonF64ToString(f64::NAN).as_str(),
            "null"
        );
        assert_eq!(
            __axle_stdlib_json_jsonF64ToString(f64::INFINITY).as_str(),
            "null"
        );
        assert_eq!(__axle_stdlib_json_jsonF64ToString(1.5).as_str(), "1.5");
    }
}
