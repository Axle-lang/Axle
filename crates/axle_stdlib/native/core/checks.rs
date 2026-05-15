//! `std/checks` — argument and state validation helpers.
//!
//! Each fn returns `bool` (true = OK, false = exception was set).
//! Codegen emits the post-call polling check so the user sees a
//! standard try/catch flow.

#![allow(clippy::not_unsafe_ptr_arg_deref)]

use axle_hir::stdlib_metadata::exception_class_name;
use axle_runtime::marshal::{AxleException, AxleString};
use axle_stdlib_macros::axle_native;

fn raise(_err: *mut AxleException, class: &'static str, msg: String) -> bool {
    // _err is unused — codegen omits the out-param; propagation
    // flows through AxleException::raise → axle_native_throw.
    AxleException::raise(class, &msg);
    false
}

#[axle_native]
fn __axle_stdlib_checks_requireTrue(
    condition: bool,
    message: AxleString,
    err: *mut AxleException,
) -> bool {
    if condition {
        true
    } else {
        raise(
            err,
            exception_class_name::ILLEGAL_ARGUMENT,
            format!("requireTrue: {}", message.as_str()),
        )
    }
}

#[axle_native]
fn __axle_stdlib_checks_requireFalse(
    condition: bool,
    message: AxleString,
    err: *mut AxleException,
) -> bool {
    if !condition {
        true
    } else {
        raise(
            err,
            exception_class_name::ILLEGAL_ARGUMENT,
            format!("requireFalse: {}", message.as_str()),
        )
    }
}

#[axle_native]
fn __axle_stdlib_checks_requirePositive(
    value: i64,
    message: AxleString,
    err: *mut AxleException,
) -> bool {
    if value > 0 {
        true
    } else {
        raise(
            err,
            exception_class_name::ILLEGAL_ARGUMENT,
            format!("requirePositive({}): {}", value, message.as_str()),
        )
    }
}

#[axle_native]
fn __axle_stdlib_checks_requireNonNegative(
    value: i64,
    message: AxleString,
    err: *mut AxleException,
) -> bool {
    if value >= 0 {
        true
    } else {
        raise(
            err,
            exception_class_name::ILLEGAL_ARGUMENT,
            format!("requireNonNegative({}): {}", value, message.as_str()),
        )
    }
}

#[axle_native]
fn __axle_stdlib_checks_requireInRange(
    value: i64,
    min: i64,
    max: i64,
    message: AxleString,
    err: *mut AxleException,
) -> bool {
    if value >= min && value <= max {
        true
    } else {
        raise(
            err,
            exception_class_name::ILLEGAL_ARGUMENT,
            format!(
                "requireInRange({} not in [{}, {}]): {}",
                value,
                min,
                max,
                message.as_str()
            ),
        )
    }
}

#[axle_native]
fn __axle_stdlib_checks_requireNonEmpty(
    s: AxleString,
    message: AxleString,
    err: *mut AxleException,
) -> bool {
    if !s.as_str().is_empty() {
        true
    } else {
        raise(
            err,
            exception_class_name::ILLEGAL_ARGUMENT,
            format!("requireNonEmpty: {}", message.as_str()),
        )
    }
}

#[axle_native]
fn __axle_stdlib_checks_checkState(
    condition: bool,
    message: AxleString,
    err: *mut AxleException,
) -> bool {
    if condition {
        true
    } else {
        raise(
            err,
            exception_class_name::ILLEGAL_ARGUMENT, // closest available
            format!("checkState: {}", message.as_str()),
        )
    }
}

#[axle_native]
fn __axle_stdlib_checks_fail(message: AxleString, err: *mut AxleException) -> bool {
    raise(
        err,
        exception_class_name::ILLEGAL_ARGUMENT,
        format!("fail: {}", message.as_str()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(x: &str) -> AxleString {
        AxleString::from_rust(x.to_string())
    }

    #[test]
    fn require_true_passes_on_true() {
        let mut e = AxleException;
        assert!(__axle_stdlib_checks_requireTrue(true, s("x"), &mut e));
    }

    #[test]
    fn require_true_throws_on_false() {
        let mut e = AxleException;
        let ok = __axle_stdlib_checks_requireTrue(false, s("x"), &mut e);
        assert!(!ok);
        assert_eq!(
            AxleException::last_raised().expect("expected throw").0,
            exception_class_name::ILLEGAL_ARGUMENT
        );
    }

    #[test]
    fn require_in_range_inclusive() {
        let mut e = AxleException;
        assert!(__axle_stdlib_checks_requireInRange(
            5,
            1,
            10,
            s("x"),
            &mut e
        ));
        assert!(__axle_stdlib_checks_requireInRange(
            1,
            1,
            10,
            s("x"),
            &mut e
        ));
        assert!(__axle_stdlib_checks_requireInRange(
            10,
            1,
            10,
            s("x"),
            &mut e
        ));
        assert!(!__axle_stdlib_checks_requireInRange(
            11,
            1,
            10,
            s("x"),
            &mut e
        ));
    }

    #[test]
    fn require_non_empty() {
        let mut e = AxleException;
        assert!(__axle_stdlib_checks_requireNonEmpty(s("x"), s("y"), &mut e));
        assert!(!__axle_stdlib_checks_requireNonEmpty(s(""), s("y"), &mut e));
    }
}
