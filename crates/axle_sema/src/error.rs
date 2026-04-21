use axle_ast::Span;
use std::fmt;

/// Semantic error code for classification
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorCode {
    E0001, // Type mismatch
    E0002, // Undefined variable
    E0003, // Duplicate declaration
    E0004, // Cannot assign to immutable
    E0005, // Unhandled exception
    E0006, // Wrong number of arguments
    E0007, // Cannot infer type
    E0008, // Break outside loop
    E0009, // Return type mismatch
    E0010, // Non-nullable used without check
    E0011, // Cannot dereference non-pointer
    E0012, // Shared without lock
    E0013, // Continue outside loop
    E0014, // Undefined type
    E0015, // Method not found on type
    E0016, // Field not found on type
    E0017, // Undefined namespace
    E0018, // Callee expression is not callable
    E0280, // own<T> parameter used more than once
    E0281, // mut<T> parameter declared but never mutated
    E0282, // Refcount operation on non-refcounted type
}

impl fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{:?}", self)
    }
}

/// Semantic error with optional hint
#[derive(Debug, Clone)]
pub struct SemanticError {
    pub code: ErrorCode,
    pub message: String,
    pub span: Span,
    pub hint: Option<String>,
}

impl SemanticError {
    /// Create a new semantic error with given code, message, and source location
    pub fn new(code: ErrorCode, message: impl Into<String>, span: Span) -> Self {
        Self {
            code,
            message: message.into(),
            span,
            hint: None,
        }
    }

    /// Create a new semantic error with code, message, source location, and helpful hint
    pub fn with_hint(
        code: ErrorCode,
        message: impl Into<String>,
        span: Span,
        hint: impl Into<String>,
    ) -> Self {
        Self {
            code,
            message: message.into(),
            span,
            hint: Some(hint.into()),
        }
    }

    /// Create a type mismatch error
    pub fn type_mismatch(message: impl Into<String>, span: Span) -> Self {
        Self::new(ErrorCode::E0001, message, span)
    }

    /// Create an undefined variable error
    pub fn undefined_variable(name: &str, span: Span) -> Self {
        Self::new(
            ErrorCode::E0002,
            format!("Undefined variable: {}", name),
            span,
        )
    }

    /// Create a duplicate declaration error
    /// TODO(04-SEMA): Not yet integrated into analyzer
    pub fn duplicate_declaration(name: &str, span: Span) -> Self {
        Self::new(
            ErrorCode::E0003,
            format!("Duplicate declaration: {}", name),
            span,
        )
    }

    /// Create an immutable assignment error
    /// TODO(04-SEMA): Not yet integrated into analyzer
    pub fn cannot_assign_immutable(name: &str, span: Span) -> Self {
        Self::new(
            ErrorCode::E0004,
            format!("Cannot assign to immutable variable: {}", name),
            span,
        )
    }

    /// Create an unhandled exception error with recovery hint
    /// TODO(04-SEMA): Not yet integrated into analyzer
    pub fn unhandled_exception(exception: &str, span: Span) -> Self {
        Self::with_hint(
            ErrorCode::E0005,
            format!(
                "Unhandled exception: {}. Must catch or declare 'throws {}'",
                exception, exception
            ),
            span,
            format!(
                "Add try/catch or declare 'throws {}' in function signature",
                exception
            ),
        )
    }

    /// Create a wrong argument count error
    pub fn wrong_argument_count(expected: usize, found: usize, span: Span) -> Self {
        Self::new(
            ErrorCode::E0006,
            format!(
                "Wrong number of arguments: expected {}, found {}",
                expected, found
            ),
            span,
        )
    }

    /// Create a type inference error with hint
    /// TODO(04-SEMA): Not yet integrated into analyzer
    pub fn cannot_infer_type(span: Span) -> Self {
        Self::with_hint(
            ErrorCode::E0007,
            "Cannot infer type: variable must have initializer or explicit type",
            span,
            "Add explicit type annotation: int x",
        )
    }

    /// Create a break-outside-loop error
    pub fn break_outside_loop(span: Span) -> Self {
        Self::new(ErrorCode::E0008, "break outside loop", span)
    }

    /// Create a continue-outside-loop error
    pub fn continue_outside_loop(span: Span) -> Self {
        Self::new(ErrorCode::E0013, "continue outside loop", span)
    }

    /// Create a return type mismatch error
    pub fn return_type_mismatch(
        expected: impl fmt::Display,
        found: impl fmt::Display,
        span: Span,
    ) -> Self {
        Self::new(
            ErrorCode::E0009,
            format!(
                "Return type mismatch: expected {}, found {}",
                expected, found
            ),
            span,
        )
    }

    /// Create a non-nullable-without-check error with hint
    /// TODO(04-SEMA): Used when safety analysis is integrated
    pub fn non_nullable_without_check(name: &str, span: Span) -> Self {
        Self::with_hint(
            ErrorCode::E0010,
            format!("Non-nullable check required for: {}", name),
            span,
            "Add null check: if (x != null) { ... }",
        )
    }

    /// Create a non-pointer dereference error
    /// TODO(04-SEMA): Used when safety analysis is integrated
    pub fn cannot_dereference_non_pointer(span: Span) -> Self {
        Self::new(
            ErrorCode::E0011,
            "Cannot dereference non-pointer type",
            span,
        )
    }

    /// Create a shared-without-lock error with hint
    /// TODO(04-SEMA): Used when safety analysis is integrated
    pub fn shared_without_lock(span: Span) -> Self {
        Self::with_hint(
            ErrorCode::E0012,
            "Cannot access shared variable without synchronized block",
            span,
            "Wrap access in: synchronized { ... }",
        )
    }

    /// Create an undefined type error
    pub fn undefined_type(type_name: &str, span: Span) -> Self {
        Self::new(
            ErrorCode::E0014,
            format!("Undefined type: {}", type_name),
            span,
        )
    }

    /// Create a method-not-found error (E0015).
    pub fn method_not_found(type_name: &str, method: &str, span: Span) -> Self {
        Self::new(
            ErrorCode::E0015,
            format!("Method `{}` not found on type `{}`", method, type_name),
            span,
        )
    }

    /// Create a field-not-found error (E0016).
    pub fn field_not_found(type_name: &str, field: &str, span: Span) -> Self {
        Self::new(
            ErrorCode::E0016,
            format!("Field `{}` not found on type `{}`", field, type_name),
            span,
        )
    }

    /// Create an undefined-namespace error (E0017).
    pub fn undefined_namespace(ns: &str, span: Span) -> Self {
        Self::new(
            ErrorCode::E0017,
            format!("Undefined namespace or type: `{}`", ns),
            span,
        )
    }

    /// Create a callee-not-callable error (E0018).
    pub fn callee_not_callable(span: Span) -> Self {
        Self::with_hint(
            ErrorCode::E0018,
            "expression is not callable — only functions, methods, and builtins can be called",
            span,
            "Did you mean to call a function? Make sure the callee is a function identifier.",
        )
    }

    /// Create an invalid defer error (defer only wraps Free or Expression statements)
    pub fn invalid_defer(span: Span) -> Self {
        Self::with_hint(
            ErrorCode::E0001,
            "defer must wrap a free() or expression statement",
            span,
            "Use: defer free(ptr); or defer expr();",
        )
    }
}

impl fmt::Display for SemanticError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "error[{}]: {}", self.code, self.message)?;
        if let Some(hint) = &self.hint {
            write!(f, "\nhelp: {}", hint)?;
        }
        Ok(())
    }
}

impl std::error::Error for SemanticError {}
