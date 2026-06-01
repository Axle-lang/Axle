//! `std/checks` — argument and state validation helpers.
//!
//! Most of the surface (`requireTrue` / `requireFalse` /
//! `requirePositive` / `requireNonNegative` / `requireInRange` /
//! `checkState` / `fail`) is now pure Axle — bodies throw
//! `IllegalArgumentException` / `IllegalStateException` directly,
//! routed through `axle_native_throw` so the runtime registry
//! resolves the cross-module class id. Only `requireNonEmpty`
//! remains native, gated on a pure-Axle string-length primitive
//! callable from stdlib scope (the existing
//! `__axle_stdlib_text___stringLength` lives in another module and
//! cross-module free-fn refs aren't wired yet — only classes are).

#![allow(clippy::not_unsafe_ptr_arg_deref)]

use axle_common::lang::exception_name as exception_class_name;
use axle_runtime::marshal::{AxleException, AxleString};
use axle_stdlib_macros::axle_native;

#[axle_native]
fn __axle_stdlib_checks_requireNonEmpty(
    s: AxleString,
    message: AxleString,
    _err: *mut AxleException,
) -> bool {
    if !s.as_str().is_empty() {
        return true;
    }
    AxleException::raise(
        exception_class_name::ILLEGAL_ARGUMENT,
        &format!("requireNonEmpty: {}", message.as_str()),
    );
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(x: &str) -> AxleString {
        AxleString::from_rust(x.to_string())
    }

    #[test]
    fn require_non_empty() {
        let mut e = AxleException;
        assert!(__axle_stdlib_checks_requireNonEmpty(s("x"), s("y"), &mut e));
        assert!(!__axle_stdlib_checks_requireNonEmpty(s(""), s("y"), &mut e));
    }
}
