//! Runtime system: function declarations and FFI bindings.

pub mod functions;
pub mod stdlib_ffi;

pub use functions::declare_runtime_functions;
