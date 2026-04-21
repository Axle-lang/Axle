//! Code generation error types.

use axle_common::Span;

/// Errors that can occur during LLVM code generation.
#[derive(Debug, Clone, thiserror::Error)]
pub enum CodegenError {
    /// Unknown type encountered during code generation.
    #[error("Unknown type: '{type_name}'")]
    UnknownType { type_name: String, span: Span },

    /// Undefined variable reference during code generation.
    #[error("Undefined variable: '{variable_name}'")]
    UndefinedVariable { variable_name: String, span: Span },

    /// Undefined function call during code generation.
    #[error("Undefined function: '{function_name}'")]
    UndefinedFunction { function_name: String, span: Span },

    /// Type mismatch in code generation.
    #[error("Type mismatch: expected '{expected}', found '{found}'")]
    TypeMismatch {
        expected: String,
        found: String,
        span: Span,
    },

    /// Invalid memory operation.
    #[error("Invalid memory operation: {message}")]
    InvalidMemoryOperation { message: String, span: Span },

    /// LLVM IR generation failed.
    #[error("LLVM error: {message}")]
    LlvmError { message: String },

    /// Type mapping failed.
    #[error("Type mapping error: {message}")]
    TypeMappingError { message: String, span: Option<Span> },

    /// Emit module error (unified error for all emission failures).
    #[error("Emit error: {message}")]
    EmitError { message: String },

    /// Invalid dereference operation.
    #[error("Invalid dereference: {message}")]
    InvalidDereference { message: String, span: Span },

    /// Function call returned void but value was expected in expression context.
    #[error("Function call returned void but value expected")]
    VoidValueExpected { span: Span },

    /// Feature not yet supported in this compiler version.
    #[error("Unsupported feature: {feature}")]
    Unsupported { feature: String },

    /// Internal codegen error.
    #[error("Internal codegen error: {message}")]
    Internal { message: String },
}

impl CodegenError {
    /// Get the error span if available.
    pub fn span(&self) -> Option<Span> {
        match self {
            CodegenError::UnknownType { span, .. }
            | CodegenError::UndefinedVariable { span, .. }
            | CodegenError::UndefinedFunction { span, .. }
            | CodegenError::TypeMismatch { span, .. }
            | CodegenError::InvalidMemoryOperation { span, .. }
            | CodegenError::InvalidDereference { span, .. }
            | CodegenError::VoidValueExpected { span } => Some(*span),
            CodegenError::TypeMappingError { span, .. } => *span,
            CodegenError::LlvmError { .. }
            | CodegenError::EmitError { .. }
            | CodegenError::Unsupported { .. }
            | CodegenError::Internal { .. } => None,
        }
    }

    /// Get an optional hint for fixing the error.
    pub fn hint(&self) -> Option<String> {
        match self {
            CodegenError::UndefinedVariable { variable_name, .. } => Some(format!(
                "Make sure '{}' is declared before use",
                variable_name
            )),
            CodegenError::UndefinedFunction { function_name, .. } => Some(format!(
                "Define function '{}' or import it from a module",
                function_name
            )),
            CodegenError::InvalidMemoryOperation { message, .. } => Some(format!(
                "Memory safety issue: {}. Use proper allocation/deallocation patterns",
                message
            )),
            _ => None,
        }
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

impl From<inkwell::builder::BuilderError> for CodegenError {
    fn from(e: inkwell::builder::BuilderError) -> Self {
        CodegenError::LlvmError { message: e.to_string() }
    }
}

/// Helper: Format a detailed error when expression type information is missing.
///
/// Used when the type map doesn't contain type information for an expression,
/// which indicates the semantic analysis phase did not properly resolve the type.
pub fn type_not_found_err(expr: &axle_ast::Expression) -> CodegenError {
    internal_err(format!(
        "Type not found for expression at byte offset {} (kind: {:?}). \
         This usually means semantic analysis didn't populate type information.",
        expr.span.start, expr.kind
    ))
}
