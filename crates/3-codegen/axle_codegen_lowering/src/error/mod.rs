//! Code generation error types.
//!
//! [`CodegenError`] is the canonical enum every codegen helper returns through
//! `Result<_, CodegenError>` (or `Result<_, Vec<CodegenError>>` at the
//! program-driver boundary). Constructor helpers ([`llvm_err`], [`emit_err`],
//! [`internal_err`], [`unsupported`]) keep call sites free of the struct-init
//! noise.
//!
//! Diagnostic message templates live in the [`msg`] sub-module
//! and are split by topic — see `msg/mod.rs` for the index.

mod codegen_error;
mod constructors;
mod ir_error;
pub(crate) mod msg;

pub use codegen_error::CodegenError;
pub use constructors::{emit_err, internal_err, llvm_err, llvm_err_vec, unsupported};

#[cfg(test)]
mod tests;
