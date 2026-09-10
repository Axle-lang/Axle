//! Fuzz target for the exception slot + registry FFI surface.
//!
//! Contract: any interleaving of `native_throw` / `has_exception` /
//! `take_exception` / `current_exception_class_id` /
//! `register_exception_class` must neither crash nor corrupt the
//! thread-local slot. (`axle_unhandled_exception` / `axle_panic_*`
//! are diverging-by-design and excluded.) Messages and class names
//! are fuzzer-driven C strings; the slot is drained at the end so
//! inputs stay independent.

#![no_main]

use std::ffi::CString;

use libfuzzer_sys::fuzz_target;

/// A fuzzed, NUL-free C string of bounded length.
fn cstring_from(bytes: &mut impl Iterator<Item = u8>) -> CString {
    let len = bytes.next().unwrap_or(0) as usize % 64;
    let raw: Vec<u8> = bytes
        .take(len)
        .map(|b| if b == 0 { 1 } else { b })
        .collect();
    CString::new(raw).unwrap_or_default()
}

fuzz_target!(|data: &[u8]| {
    let mut bytes = data.iter().copied();
    while let Some(op) = bytes.next() {
        match op % 5 {
            0 => {
                let kind = cstring_from(&mut bytes);
                let msg = cstring_from(&mut bytes);
                // SAFETY: both pointers are valid NUL-terminated
                // strings for the duration of the call.
                unsafe {
                    axle_runtime::exception::axle_native_throw(kind.as_ptr(), msg.as_ptr());
                }
            }
            1 => {
                // SAFETY: no preconditions (thread-local read).
                let _ = unsafe { axle_runtime::exception::axle_has_exception() };
            }
            2 => {
                // SAFETY: no preconditions; a null return (no pending
                // exception) is part of the contract.
                let _ = unsafe { axle_runtime::exception::axle_take_exception() };
            }
            3 => {
                // SAFETY: thread-local read.
                let _ = unsafe { axle_runtime::exception::axle_current_exception_class_id() };
            }
            _ => {
                let name = cstring_from(&mut bytes);
                let class_id = bytes.next().unwrap_or(0) as u32;
                // SAFETY: `name` is a valid NUL-terminated string for
                // the duration of the call.
                unsafe {
                    axle_runtime::exception::axle_register_exception_class(name.as_ptr(), class_id);
                }
            }
        }
    }
    // Drain any pending exception so the next input starts clean.
    // SAFETY: thread-local take, no preconditions.
    let _ = unsafe { axle_runtime::exception::axle_take_exception() };
});
