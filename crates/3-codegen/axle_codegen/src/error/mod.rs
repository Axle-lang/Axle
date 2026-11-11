//! Code generation error types.
//!
//! [`CodegenError`] is the canonical enum every codegen helper
//! returns through `Result<_, CodegenError>` (or
//! `Result<_, Vec<CodegenError>>` at the program-driver
//! boundary). Constructor helpers (`llvm_err`, `emit_err`,
//! `internal_err`, `unsupported`) keep call sites free of the
//! struct-init noise.
//!
//! Diagnostic message templates live in the [`msg`] sub-module
//! and are split by topic — see `msg/mod.rs` for the index.

use axle_codegen_kernel::ir::IrError;

pub mod msg;

/// Errors that can occur during LLVM code generation.
///
/// The set is this narrow because sema owns everything a *program* can get
/// wrong — unknown type, undefined variable or function, type mismatch,
/// invalid memory op, void-value misuse — and refuses it with a spanned
/// `SemanticError` before codegen runs. What is left here is the back end's
/// own failures: LLVM refused the IR, the host refused a file, or the two
/// phases stopped agreeing about a fact.
#[derive(Debug, Clone, thiserror::Error)]
pub enum CodegenError {
    /// LLVM IR generation failed (builder error wrapped or message).
    #[error("LLVM error: {message}")]
    LlvmError { message: String },

    /// Emit module error (unified error for all emission failures).
    #[error("Emit error: {message}")]
    EmitError { message: String },

    /// Feature not yet supported in this compiler version.
    #[error("Unsupported feature: {feature}")]
    Unsupported { feature: String },

    /// Internal codegen error — invariant violation, contract
    /// breach, or a sema bug that slipped through.
    #[error("Internal codegen error: {message}")]
    Internal { message: String },

    /// One of the Axle staticlibs a binary links (`binary::lib_lookup`'s
    /// `ARCHIVES`) was not found in any searched location. Surfaced as a
    /// dedicated variant — and detected before the LLVM module is
    /// produced — so the user never sees a misleading
    /// `LLVM error: …` prefix for a missing-file problem. `searched`
    /// carries every path tried, in order, because the usual cause is a
    /// tree where the archive exists under a layout the search does not
    /// cover.
    #[error(
        "{lib_name} not found.\n\
             Searched (in order):\n\
             {searched}\n\
             Drop {lib_name} next to axle.exe, or set AXLE_LIB_DIR to its folder."
    )]
    RuntimeLibNotFound { lib_name: String, searched: String },

    /// The Windows system libraries an image links (`binary::system_libs`)
    /// were not found. They ship with neither Axle nor Windows, so this is
    /// the first thing a machine without Visual Studio meets, and it is
    /// reported as a missing toolchain with the two ways out instead of as a
    /// linker failure about a file the user never named.
    #[error(
        "Windows system libraries not found: {missing}.\n\
             Looked in: {searched}\n\
             Install the Visual Studio Build Tools with \"Desktop development with C++\", \
             or set AXLE_SYSROOT to a folder holding crt/lib, sdk/lib/um and sdk/lib/ucrt.\n\
             `axle toolchain status` shows what this machine has."
    )]
    SystemLibsNotFound { missing: String, searched: String },
}

impl CodegenError {
    /// Source span associated with the error, if any.
    ///
    /// Always `None`: no variant carries one, because a codegen error is
    /// either module-wide (`LlvmError`, `EmitError`, `RuntimeLibNotFound`,
    /// `SystemLibsNotFound`)
    /// or about a shape rather than a place (`Internal`, `Unsupported`).
    /// The accessor exists so the printers do not have to know that — both
    /// `axle_cli`'s `print_codegen_errors` and `axle_mcp`'s `from_codegen`
    /// ask, and fall back to a header-only report. Giving `Internal` a span
    /// is then one variant's change, not every caller's.
    pub fn span(&self) -> Option<axle_diagnostics::Span> {
        None
    }

    /// Hint string for fixing the error, if any.
    ///
    /// Always `None`, and read by the same two printers as [`Self::span`] —
    /// the diagnostic detail a codegen fault has lives in its message, since
    /// there is no user action for "the two phases disagree".
    pub fn hint(&self) -> Option<String> {
        None
    }
}

/// Helper to create a `CodegenError::LlvmError` without inline `.to_string()`.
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

/// Helper to create a `CodegenError::EmitError` without inline `.to_string()`.
///
/// Reduces boilerplate in `.map_err(|_| emit_err("message"))` patterns.
pub fn emit_err(message: impl Into<String>) -> CodegenError {
    CodegenError::EmitError {
        message: message.into(),
    }
}

/// Helper to create a `CodegenError::Internal` without inline struct syntax.
///
/// Reduces boilerplate in `.map_err(|_| internal_err("message"))` patterns.
pub fn internal_err(message: impl Into<String>) -> CodegenError {
    CodegenError::Internal {
        message: message.into(),
    }
}

/// Helper to create a `CodegenError::Unsupported` without inline struct
/// syntax. Mirrors [`internal_err`] / [`llvm_err`] / [`emit_err`] — the
/// codegen uses this to signal features the HIR accepts but the
/// backend has not yet lowered (e.g. `try/catch`, lambda capture,
/// `Range<T>`).
pub fn unsupported(feature: impl Into<String>) -> CodegenError {
    CodegenError::Unsupported {
        feature: feature.into(),
    }
}

impl From<IrError> for CodegenError {
    fn from(e: IrError) -> Self {
        match e {
            // LLVM's own refusal keeps its `LlvmError` mapping.
            IrError::Builder(message) => CodegenError::LlvmError { message },
            // A structural violation the kernel refused to assemble is a
            // sema↔codegen contract breach → a typed internal error.
            IrError::Shape { invariant, detail } => match detail {
                Some(d) => internal_err(msg::ir_shape_violation_detailed(invariant, &d)),
                None => internal_err(msg::ir_shape_violation(invariant)),
            },
            // A call the kernel is not defined on — same typed internal error,
            // because both are a compiler fault the user can do nothing about,
            // but the message carries the argument so the report names the call
            // site's mistake rather than the IR it would have produced.
            IrError::IllegalArgument { what, got } => {
                internal_err(msg::ir_shape_violation_detailed(what, &got))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_hir::{MethodId, TypeId};

    use super::*;

    /// Each constructor maps to its enum variant and the `thiserror`
    /// `Display` carries the documented stable prefix — the wording
    /// the CLI / LSP print verbatim.
    #[test]
    fn test_constructors_carry_their_stable_display_prefix() {
        assert!(matches!(llvm_err("x"), CodegenError::LlvmError { .. }));
        assert_eq!(llvm_err("x").to_string(), "LLVM error: x");

        assert!(matches!(emit_err("x"), CodegenError::EmitError { .. }));
        assert_eq!(emit_err("x").to_string(), "Emit error: x");

        assert!(matches!(internal_err("x"), CodegenError::Internal { .. }));
        assert_eq!(internal_err("x").to_string(), "Internal codegen error: x");

        assert!(matches!(unsupported("x"), CodegenError::Unsupported { .. }));
        assert_eq!(unsupported("x").to_string(), "Unsupported feature: x");
    }

    /// The driver-boundary wrapper yields exactly one error carrying
    /// the same message as the scalar constructor.
    #[test]
    fn test_llvm_err_vec_wraps_single_message() {
        let v = llvm_err_vec("boom");
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].to_string(), "LLVM error: boom");
    }

    /// An id-parametrised factory weaves the newtype's `.0` into the
    /// message — locking the rendering against silent drift.
    #[test]
    fn test_struct_layout_missing_renders_typeid() {
        let m = msg::struct_layout_missing(TypeId::new(7));
        assert!(m.contains("TypeId(7)"), "got: {m}");
    }

    /// `method_out_of_range(method, class)` must keep the two ids in
    /// the documented order — an argument inversion would swap them
    /// in the text without a type error (anti-inversion guard).
    #[test]
    fn test_method_out_of_range_keeps_id_order() {
        let m = msg::method_out_of_range(MethodId::new(2), TypeId::new(5));
        let method_pos = m.find("MethodId(2)").expect("method id present");
        let class_pos = m.find("TypeId(5)").expect("class id present");
        assert!(
            method_pos < class_pos,
            "MethodId must precede TypeId in the message; got: {m}"
        );
    }

    /// The error case: a `BuilderError` converts into the `LlvmError`
    /// variant (CONV-033 — at least one error path covered).
    #[test]
    fn test_from_builder_error_produces_llvm_error_variant() {
        let e: CodegenError = IrError::Builder("the builder is not positioned".into()).into();
        assert!(matches!(e, CodegenError::LlvmError { .. }));
    }
}
