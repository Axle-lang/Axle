//! Axle Standard Library — Rust Runtime
//!
//! Real implementations of I/O, networking, concurrency, and collections.
//! Types are opaque handles passed between Axle code and Rust.

pub mod io;
pub mod net;
pub mod concurrent;
pub mod collections;
pub mod ffi;  // FFI exports for LLVM codegen
pub mod errors;

pub use errors::{AxleError, AxleResult};

/// Print a value to stdout (builtin)
pub fn print(value: &str) {
    println!("{}", value);
}

pub const STDLIB_VERSION: &str = "0.1.0";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_stdlib_available() {
        assert_eq!(STDLIB_VERSION, "0.1.0");
    }
}
