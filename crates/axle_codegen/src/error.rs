//! Code generation error types.

use axle_ast::span::Span;

/// Errors that can occur during LLVM code generation.
#[derive(Debug, Clone)]
pub enum CodegenError {
    /// Unknown type encountered during code generation.
    UnknownType {
        type_name: String,
        span: Span,
    },

    /// Undefined variable reference during code generation.
    UndefinedVariable {
        variable_name: String,
        span: Span,
    },

    /// Undefined function call during code generation.
    UndefinedFunction {
        function_name: String,
        span: Span,
    },

    /// Type mismatch in code generation.
    TypeMismatch {
        expected: String,
        found: String,
        span: Span,
    },

    /// Invalid memory operation.
    InvalidMemoryOperation {
        message: String,
        span: Span,
    },

    /// LLVM IR generation failed.
    LlvmError {
        message: String,
    },

    /// Type mapping failed.
    TypeMappingError {
        message: String,
        span: Option<Span>,
    },

    /// Function not found.
    FunctionNotFound {
        name: String,
        span: Span,
    },

    /// Invalid dereference operation.
    InvalidDereference {
        message: String,
        span: Span,
    },

    /// Internal codegen error.
    Internal {
        message: String,
    },
}

impl CodegenError {
    /// Get the error message.
    pub fn message(&self) -> String {
        match self {
            CodegenError::UnknownType { type_name, .. } => {
                format!("Unknown type: '{}'", type_name)
            }
            CodegenError::UndefinedVariable { variable_name, .. } => {
                format!("Undefined variable: '{}'", variable_name)
            }
            CodegenError::UndefinedFunction { function_name, .. } => {
                format!("Undefined function: '{}'", function_name)
            }
            CodegenError::TypeMismatch { expected, found, .. } => {
                format!("Type mismatch: expected '{}', found '{}'", expected, found)
            }
            CodegenError::InvalidMemoryOperation { message, .. } => {
                format!("Invalid memory operation: {}", message)
            }
            CodegenError::LlvmError { message } => {
                format!("LLVM error: {}", message)
            }
            CodegenError::TypeMappingError { message, .. } => {
                format!("Type mapping error: {}", message)
            }
            CodegenError::FunctionNotFound { name, .. } => {
                format!("Function not found: '{}'", name)
            }
            CodegenError::InvalidDereference { message, .. } => {
                format!("Invalid dereference: {}", message)
            }
            CodegenError::Internal { message } => {
                format!("Internal codegen error: {}", message)
            }
        }
    }

    /// Get the error span if available.
    pub fn span(&self) -> Option<Span> {
        match self {
            CodegenError::UnknownType { span, .. }
            | CodegenError::UndefinedVariable { span, .. }
            | CodegenError::UndefinedFunction { span, .. }
            | CodegenError::TypeMismatch { span, .. }
            | CodegenError::InvalidMemoryOperation { span, .. }
            | CodegenError::FunctionNotFound { span, .. }
            | CodegenError::InvalidDereference { span, .. } => Some(*span),
            CodegenError::TypeMappingError { span, .. } => *span,
            CodegenError::LlvmError { .. } | CodegenError::Internal { .. } => None,
        }
    }

    /// Get an optional hint for fixing the error.
    pub fn hint(&self) -> Option<String> {
        match self {
            CodegenError::UndefinedVariable { variable_name, .. } => {
                Some(format!(
                    "Make sure '{}' is declared before use",
                    variable_name
                ))
            }
            CodegenError::UndefinedFunction { function_name, .. } => {
                Some(format!(
                    "Define function '{}' or import it from a module",
                    function_name
                ))
            }
            CodegenError::InvalidMemoryOperation { message, .. } => {
                Some(format!("Memory safety issue: {}. Use proper allocation/deallocation patterns", message))
            }
            _ => None,
        }
    }
}
