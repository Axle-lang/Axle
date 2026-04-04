//! Safety error types for memory safety analysis.

use axle_ast::span::Span;

/// Result type for safety analysis.
pub type SafetyResult<T> = Result<T, Vec<SafetyError>>;

/// Represents all possible memory safety violations.
#[derive(Debug, Clone)]
pub enum SafetyError {
    /// Use-after-free: pointer used after being freed.
    ///
    /// Example: `free(p); *p;`
    UseAfterFree {
        variable: String,
        use_span: Span,
        free_span: Option<Span>,
    },

    /// Conditional use-after-free: pointer may have been freed.
    ///
    /// Example: `if (cond) { free(p); } *p;`
    ConditionalUseAfterFree {
        variable: String,
        use_span: Span,
        free_span: Span,
    },

    /// Double-free: pointer freed more than once.
    ///
    /// Example: `free(p); free(p);`
    DoubleFree {
        variable: String,
        first_free_span: Span,
        second_free_span: Span,
    },

    /// Conditional double-free: pointer may be freed twice.
    ///
    /// Example:
    /// ```ignore
    /// free(p);
    /// if (cond) { free(p); }
    /// ```
    ConditionalDoubleFree {
        variable: String,
        first_free_span: Span,
        second_free_span: Span,
    },

    /// Null dereference: nullable pointer used without null check.
    ///
    /// Example: `var x: i32|null; x.field;`
    NullDereference { variable: String, span: Span },

    /// Conditional null dereference: pointer may be null.
    ///
    /// Example: `if (x == null) { /* ... */ } x.field;`
    ConditionalNullDereference { variable: String, span: Span },

    /// Array bounds violation: constant index out of bounds.
    ///
    /// Example: `var a: i32[5]; a[10];`
    OutOfBounds { index: i64, size: usize, span: Span },

    /// Negative array index.
    ///
    /// Example: `var a: i32[5]; a[-1];`
    NegativeIndex { index: i64, span: Span },

    /// Data race: shared variable accessed without lock.
    ///
    /// Example: `shared var counter: i32; counter++;`
    DataRace {
        variable: String,
        span: Span,
        access_type: AccessType,
    },

    /// Invalid memory model: pointer used in incompatible way.
    InvalidMemoryModel { message: String, span: Span },
}

impl SafetyError {
    /// Get a user-friendly error message.
    pub fn message(&self) -> String {
        match self {
            SafetyError::UseAfterFree { variable, .. } => {
                format!("Use of '{}' after free", variable)
            }
            SafetyError::ConditionalUseAfterFree { variable, .. } => {
                format!("'{}' may have been freed", variable)
            }
            SafetyError::DoubleFree { variable, .. } => {
                format!("'{}' freed twice", variable)
            }
            SafetyError::ConditionalDoubleFree { variable, .. } => {
                format!("'{}' may be freed twice", variable)
            }
            SafetyError::NullDereference { variable, .. } => {
                format!("Null dereference of '{}'", variable)
            }
            SafetyError::ConditionalNullDereference { variable, .. } => {
                format!("'{}' may be null", variable)
            }
            SafetyError::OutOfBounds { index, size, .. } => {
                format!("Array index {} out of bounds (size {})", index, size)
            }
            SafetyError::NegativeIndex { index, .. } => {
                format!("Negative array index {}", index)
            }
            SafetyError::DataRace {
                variable,
                access_type,
                ..
            } => {
                format!(
                    "Data race: shared variable '{}' accessed for {} without lock",
                    variable, access_type
                )
            }
            SafetyError::InvalidMemoryModel { message, .. } => message.clone(),
        }
    }

    /// Get the span where the error occurs.
    pub fn span(&self) -> Span {
        match self {
            SafetyError::UseAfterFree { use_span, .. } => *use_span,
            SafetyError::ConditionalUseAfterFree { use_span, .. } => *use_span,
            SafetyError::DoubleFree {
                second_free_span, ..
            } => *second_free_span,
            SafetyError::ConditionalDoubleFree {
                second_free_span, ..
            } => *second_free_span,
            SafetyError::NullDereference { span, .. } => *span,
            SafetyError::ConditionalNullDereference { span, .. } => *span,
            SafetyError::OutOfBounds { span, .. } => *span,
            SafetyError::NegativeIndex { span, .. } => *span,
            SafetyError::DataRace { span, .. } => *span,
            SafetyError::InvalidMemoryModel { span, .. } => *span,
        }
    }

    /// Get a hint for fixing the error.
    pub fn hint(&self) -> Option<String> {
        match self {
            SafetyError::UseAfterFree { variable, .. } => {
                Some(format!("'{}' was freed here. Move the usage before the free(), or remove the free() if it's automatic (defer)", variable))
            }
            SafetyError::ConditionalUseAfterFree { variable, .. } => {
                Some(format!("'{}' may have been freed in some control flow paths. Ensure it's still alive before using", variable))
            }
            SafetyError::DoubleFree { variable, .. } => {
                Some(format!("'{}' is freed twice. Remove one free() or use defer for automatic cleanup", variable))
            }
            SafetyError::ConditionalDoubleFree { variable, .. } => {
                Some(format!("'{}' may be freed twice in different branches. Ensure it's freed only once", variable))
            }
            SafetyError::NullDereference { variable, .. } => {
                Some(format!("Check that '{}' is not null before dereferencing it", variable))
            }
            SafetyError::ConditionalNullDereference { variable, .. } => {
                Some(format!("'{}' may be null in some control flow paths. Add a null check", variable))
            }
            SafetyError::OutOfBounds { .. } => {
                Some("Use a dynamic bounds check or ensure the index is in range".to_string())
            }
            SafetyError::NegativeIndex { .. } => {
                Some("Array indices must be non-negative".to_string())
            }
            SafetyError::DataRace { variable, .. } => {
                Some(format!("Wrap all accesses to '{}' in synchronized(lock) {{ ... }}", variable))
            }
            SafetyError::InvalidMemoryModel { .. } => None,
        }
    }
}

impl std::fmt::Display for SafetyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message())
    }
}

impl std::error::Error for SafetyError {}

/// Type of memory access (read or write).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccessType {
    Read,
    Write,
}

impl std::fmt::Display for AccessType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AccessType::Read => write!(f, "reading"),
            AccessType::Write => write!(f, "writing"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_error_message_use_after_free() {
        let err = SafetyError::UseAfterFree {
            variable: "p".to_string(),
            use_span: Span::new(0, 1),
            free_span: Some(Span::new(0, 1)),
        };
        assert_eq!(err.message(), "Use of 'p' after free");
    }

    #[test]
    fn test_error_message_out_of_bounds() {
        let err = SafetyError::OutOfBounds {
            index: 10,
            size: 5,
            span: Span::new(0, 1),
        };
        assert_eq!(err.message(), "Array index 10 out of bounds (size 5)");
    }

    #[test]
    fn test_error_message_null_dereference() {
        let err = SafetyError::NullDereference {
            variable: "x".to_string(),
            span: Span::new(0, 1),
        };
        assert_eq!(err.message(), "Null dereference of 'x'");
    }

    #[test]
    fn test_access_type_display() {
        assert_eq!(AccessType::Read.to_string(), "reading");
        assert_eq!(AccessType::Write.to_string(), "writing");
    }
}
