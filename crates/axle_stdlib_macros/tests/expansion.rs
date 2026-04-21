//! Integration tests for `#[axle_native]`.
//!
//! Audit `AXLE_STDLIB_REFONTE.md` §5.3. Each test applies the
//! macro to a plain Rust function and asserts the emitted function
//! is callable under its original name — which, since the macro
//! adds `#[no_mangle] pub extern "C"`, also confirms the symbol
//! reaches the archive. The "nm finds the symbol" check is done
//! by the downstream `axle_stdlib` crate's tests once the real
//! impls are annotated.

use axle_stdlib_macros::axle_native;

#[axle_native]
fn __axle_stdlib_macros_tests_identity_i32(x: i32) -> i32 {
    x
}

#[axle_native]
fn __axle_stdlib_macros_tests_noop() {}

#[axle_native]
fn __axle_stdlib_macros_tests_sum(a: i64, b: i64) -> i64 {
    a + b
}

#[test]
fn annotated_fn_is_callable_under_its_rust_name() {
    assert_eq!(__axle_stdlib_macros_tests_identity_i32(42), 42);
    __axle_stdlib_macros_tests_noop();
    assert_eq!(__axle_stdlib_macros_tests_sum(2, 3), 5);
}

#[test]
fn annotated_fn_has_extern_c_abi() {
    // If the macro emitted the wrong ABI this coercion would fail
    // at compile time.
    let ptr: extern "C" fn(i32) -> i32 = __axle_stdlib_macros_tests_identity_i32;
    assert_eq!(ptr(7), 7);
    let ptr2: extern "C" fn(i64, i64) -> i64 = __axle_stdlib_macros_tests_sum;
    assert_eq!(ptr2(10, 11), 21);
}
