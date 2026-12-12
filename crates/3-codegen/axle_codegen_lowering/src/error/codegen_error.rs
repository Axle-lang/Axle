//! [`CodegenError`], the one error type every back-end phase returns.
//!
//! Exit invariant: no variant carries a source span; a codegen fault is
//! module-wide or about a shape, never a place.

use axle_link::LinkError;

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

    /// The link failed, or what it needs was not found. Carried whole, so the
    /// user reads the link step's own wording.
    #[error(transparent)]
    Link(#[from] LinkError),
}

impl CodegenError {
    /// Source span associated with the error, if any.
    ///
    /// Always `None`: no variant carries one, because a codegen error is
    /// either module-wide (`LlvmError`, `EmitError`, `Link`)
    /// or about a shape rather than a place (`Internal`, `Unsupported`).
    ///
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
