//! One-line constructors for each [`CodegenError`] variant, so a
//! `.map_err(|_| internal_err("…"))` call site carries no struct syntax.

use super::CodegenError;

/// Helper to create a [`CodegenError::LlvmError`] without inline
/// `.to_string()`.
///
/// Reduces boilerplate in `.map_err(|_| llvm_err("message"))` patterns.
pub fn llvm_err(message: impl Into<String>) -> CodegenError {
    CodegenError::LlvmError {
        message: message.into(),
    }
}

/// Driver-boundary variant of [`llvm_err`]: wraps the same
/// `LlvmError` in a single-element `Vec`, matching the
/// `Result<_, Vec<CodegenError>>` shape returned by the public
/// `Compiler::compile_*` entry points.
pub fn llvm_err_vec(message: impl Into<String>) -> Vec<CodegenError> {
    vec![llvm_err(message)]
}

/// Helper to create a [`CodegenError::EmitError`] without inline
/// `.to_string()`.
///
/// Reduces boilerplate in `.map_err(|_| emit_err("message"))` patterns.
pub fn emit_err(message: impl Into<String>) -> CodegenError {
    CodegenError::EmitError {
        message: message.into(),
    }
}

/// Helper to create a [`CodegenError::Internal`] without inline struct syntax.
///
/// Reduces boilerplate in `.map_err(|_| internal_err("message"))` patterns.
pub fn internal_err(message: impl Into<String>) -> CodegenError {
    CodegenError::Internal {
        message: message.into(),
    }
}

/// Helper to create a [`CodegenError::Unsupported`] without inline struct
/// syntax. Mirrors [`internal_err`] / [`llvm_err`] / [`emit_err`] — the codegen
/// uses this to signal features the HIR accepts but the backend has not yet
/// lowered (e.g. `try/catch`, lambda capture, `Range<T>`).
pub fn unsupported(feature: impl Into<String>) -> CodegenError {
    CodegenError::Unsupported {
        feature: feature.into(),
    }
}
