use axle_ast::Span;
use std::fmt;

/// Semantic error code for classification.
///
/// Retired codes (E0007, E0010-E0012) were only produced by
/// constructor helpers that no pass actually called; they are
/// reservable for future re-use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorCode {
    E0001, // Type mismatch
    E0002, // Undefined variable
    E0003, // Duplicate declaration
    E0004, // Cannot assign to immutable / access violation
    E0005, // Unhandled exception
    E0006, // Wrong number of arguments
    E0008, // Break outside loop
    E0009, // Return type mismatch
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

    /// Create a duplicate declaration error (E0003).
    pub fn duplicate_declaration(name: &str, span: Span) -> Self {
        Self::new(
            ErrorCode::E0003,
            format!("Duplicate declaration: {}", name),
            span,
        )
    }

    /// Create a wrong argument count error (E0006).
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

    /// Create a break-outside-loop error (E0008).
    pub fn break_outside_loop(span: Span) -> Self {
        Self::new(ErrorCode::E0008, "break outside loop", span)
    }

    /// Create a continue-outside-loop error (E0013).
    pub fn continue_outside_loop(span: Span) -> Self {
        Self::new(ErrorCode::E0013, "continue outside loop", span)
    }

    /// Create a return type mismatch error (E0009).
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

    /// Create an invalid assignment target error (E0001). Emitted
    /// when the AST on the LHS of `=` isn't one of the five allowed
    /// lvalue shapes.
    pub fn invalid_assignment_target(span: Span) -> Self {
        Self::new(ErrorCode::E0001, "invalid assignment target", span)
    }

    /// Create a `this`-outside-class error (E0001). Emitted by
    /// [`crate::hir_builder::expr::this_expr::check`] when
    /// `ctx.current_class` is `None`.
    pub fn this_outside_class(span: Span) -> Self {
        Self::new(ErrorCode::E0001, "`this` used outside of a class method", span)
    }

    /// Create an immutable-assignment error (E0004) — `x = v` where
    /// the binding was declared `const` / without `mut`.
    pub fn immutable_assignment(name: &str, span: Span) -> Self {
        Self::new(
            ErrorCode::E0004,
            format!("Cannot assign to immutable variable '{}'", name),
            span,
        )
    }

    /// Create a duplicate-parameter error (E0003) — two parameters
    /// of the same function share a name.
    pub fn duplicate_parameter(name: &str, span: Span) -> Self {
        Self::new(
            ErrorCode::E0003,
            format!("Duplicate parameter name '{}'", name),
            span,
        )
    }

    /// Create a missing-return-value error (E0009) — bare `return;`
    /// inside a function whose declared return type is non-Unit.
    pub fn missing_return_value(span: Span) -> Self {
        Self::new(ErrorCode::E0009, "Missing return value", span)
    }

    /// Create an own-parameter-multi-use error (E0280). `name` is
    /// the parameter name; `uses` the count we observed.
    pub fn own_param_multi_use(name: &str, uses: usize, span: Span) -> Self {
        Self::new(
            ErrorCode::E0280,
            format!(
                "own<{name}> parameter '{name}' used {uses} times; \
                 ownership may only be consumed once",
                name = name,
                uses = uses,
            ),
            span,
        )
    }

    /// Create a mut-parameter-never-mutated error (E0281) — the
    /// body never writes to the parameter that was declared `mut<>`.
    pub fn mut_param_never_mutated(name: &str, span: Span) -> Self {
        Self::new(
            ErrorCode::E0281,
            format!(
                "mut<> parameter '{}' is never mutated; drop the 'mut<>' qualifier",
                name
            ),
            span,
        )
    }

    /// Create a prelude-name-reserved error (E0003) — a top-level
    /// user `fn` tried to shadow a prelude name.
    pub fn prelude_name_reserved(name: &str, span: Span) -> Self {
        Self::new(
            ErrorCode::E0003,
            format!(
                "`{}` is a reserved prelude function name and \
                 cannot be redeclared at the top level. \
                 Define a method on a class instead if you need a custom `{}`.",
                name, name
            ),
            span,
        )
    }

    /// Create a missing-return error (E0001) — a non-Unit function
    /// whose body doesn't terminate on every path.
    pub fn missing_return(fn_name: &str, return_ty: impl fmt::Debug, span: Span) -> Self {
        Self::new(
            ErrorCode::E0001,
            format!(
                "Function '{}' with return type '{:?}' is missing a return statement",
                fn_name, return_ty
            ),
            span,
        )
    }

    /// Create a non-bool condition error (E0001) — `if` / `while` /
    /// `do-while` expects a `bool`. `context` is the control-flow
    /// keyword so the diagnostic reads naturally.
    pub fn non_bool_condition(
        context: &str,
        found: impl fmt::Debug,
        span: Span,
    ) -> Self {
        Self::new(
            ErrorCode::E0001,
            format!("{} condition must be boolean, got {:?}", context, found),
            span,
        )
    }

    /// Create a return-type-mismatch error (E0001 variant — the
    /// existing `return_type_mismatch` uses E0009 for bare `return;`
    /// with a missing value; this one is for `return expr` whose
    /// type doesn't match the declared return).
    pub fn return_expr_type_mismatch(
        expected: impl fmt::Debug,
        found: impl fmt::Debug,
        span: Span,
    ) -> Self {
        Self::new(
            ErrorCode::E0001,
            format!("Return type mismatch: expected {:?}, found {:?}", expected, found),
            span,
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

    /// Create a throw-not-throwable error (E0001) — `throw` expects
    /// a heap reference (typically a `new SomeException(...)`), not
    /// a primitive. Emitted by
    /// [`crate::hir_builder::stmt::exceptions::throw`]; audit E7 /
    /// BUG-CG-08 lifted this from a post-codegen crash into a real
    /// sema diagnostic.
    pub fn throw_not_throwable(found: &str, span: Span) -> Self {
        Self::with_hint(
            ErrorCode::E0001,
            format!(
                "`throw` expects a throwable object (heap reference), got {}",
                found,
            ),
            span,
            "Use `throw new SomeException(...)` — exceptions must be \
             heap-allocated class instances.",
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
