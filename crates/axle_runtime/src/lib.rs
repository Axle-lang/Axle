//! Runtime library for Axle language.
//!
//! Provides runtime support for concurrent programs, memory management, and standard operations.

#[allow(unsafe_code)]
pub mod arena;
#[allow(unsafe_code)]
pub mod exception;
#[allow(unsafe_code)]
pub mod ffi;
#[allow(unsafe_code)]
pub mod mutex;
#[allow(unsafe_code)]
pub mod refcount;

/// Initialize the Axle runtime.
pub fn init() {
    // TODO: Initialize runtime components
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_runtime_init() {
        init();
    }
}
