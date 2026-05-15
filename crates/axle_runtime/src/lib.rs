//! Runtime library for Axle.
//!
//! Provides runtime support for concurrent programs, memory
//! management, and exception handling. Each submodule is exported
//! directly for consumption by the generated LLVM IR and by
//! `axle_stdlib`.

#[allow(unsafe_code)]
pub mod arena;
#[allow(unsafe_code)]
pub mod exception;
#[allow(unsafe_code)]
pub mod ffi;
#[allow(unsafe_code)]
pub mod memory;
#[allow(unsafe_code)]
pub mod mutex;
#[allow(unsafe_code)]
pub mod refcount;
#[allow(unsafe_code)]
pub mod thread;

/// Runtime metadata blob merged into `StdlibMetadata` by the pipeline.
/// Empty on this branch — runtime classes ship with the stdlib branch.
pub const RUNTIME_METADATA: &[u8] = &[];
