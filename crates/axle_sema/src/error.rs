use axle_ast::Span;
use std::fmt;

/// Semantic error code for classification.
///
/// Retired codes (E0007, E0010-E0012) were only produced by
/// constructor helpers that no pass actually called; they are
/// reservable for future re-use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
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
    E0019, // Division by zero (literal RHS)
    E0021, // Unreachable code after a terminator
    E0280, // own<T> parameter used more than once
    E0281, // mut<T> parameter declared but never mutated
    E0282, // Refcount operation on non-refcounted type
    // ── Bounds checking (audit `axle_bounds_check_audit.md`).
    /// Index proven out of bounds (literal or static range overflows).
    E0293,
    /// Index proven negative.
    E0294,
    /// Index not statically provable; user must add an `if` guard.
    E0295,
    // ── Vague-4 flow-sensitive ownership diagnostics (AXLE_REARCHITECTURE.md §3.7).
    /// `own<T>` consumed multiple times along a control-flow path.
    /// Refines E0280 with branch-awareness.
    E0501,
    /// `own<T>` argument transferred from a binding the caller only
    /// borrowed. The caller can't move what it doesn't own.
    E0504,
    /// Conditional consume: one branch consumed the binding, another
    /// reached past it without consuming, and a later read merges
    /// them into a `MaybeConsumed` state.
    E0505,
    /// Use after free — a binding read after `free(x)` has dropped it.
    E0506,
    /// Refcount imbalance — `__retain(x)` calls outnumber
    /// `__release(x)` calls (or vice versa) on a binding.
    E0508,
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

    /// Stdlib class declares a method that's absent from the
    /// module's generated metadata. Surfaced through the normal
    /// error channel so stdlib-build drift is visible in CI logs.
    pub fn stdlib_method_missing_metadata(
        method: &str,
        class: &str,
        module: &str,
        span: Span,
    ) -> Self {
        Self::new(
            ErrorCode::E0015,
            format!(
                "stdlib method `{}` declared by class `{}` is missing \
                 from module `{}`'s metadata — method will not be registered",
                method, class, module
            ),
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

    /// E0004 — visibility violation on a field access. The owning
    /// class declares the field as `private` / `protected` and the
    /// access site lies outside the class's compilation unit.
    pub fn field_not_visible(field: &str, visibility: axle_ast::Visibility, span: Span) -> Self {
        Self::new(
            ErrorCode::E0004,
            format!(
                "Cannot access field `{}` — it is `{:?}` and \
                 its owning class was not declared in this module.",
                field, visibility
            ),
            span,
        )
    }

    /// E0005 — a call site may propagate an exception that is
    /// neither caught locally nor declared in the enclosing
    /// function's `throws` clause.
    pub fn unhandled_exception_from_call(callee: &str, exception: &str, span: Span) -> Self {
        Self::new(
            ErrorCode::E0005,
            format!(
                "Call to `{}` may throw `{}`, which is neither \
                 caught nor declared in this function's \
                 `throws` clause.",
                callee, exception
            ),
            span,
        )
    }

    /// E0002 — a user identifier starts with the compiler-reserved
    /// `__` prefix. Allowed inside stdlib sources only.
    pub fn reserved_internal_identifier(name: &str, span: Span) -> Self {
        Self::new(
            ErrorCode::E0002,
            format!(
                "Identifier `{}` is reserved for the compiler and \
                 standard library — names starting with `__` cannot \
                 be used in user code.",
                name
            ),
            span,
        )
    }

    /// E0003 — a `let` / `const` re-declares a name that already
    /// exists in the same scope frame. Shadowing an outer frame is
    /// allowed (handled separately).
    pub fn duplicate_variable_in_scope(name: &str, span: Span) -> Self {
        Self::new(
            ErrorCode::E0003,
            format!("Duplicate variable '{}' in the same scope", name),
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

    /// Statement appears after an unconditional terminator
    /// (`return`, `throw`, `break`, `continue`) on the same path —
    /// it can never execute. Audit `axle_sema_i64_audit.md` §2.3.
    pub fn unreachable_code(span: Span) -> Self {
        Self::with_hint(
            ErrorCode::E0021,
            "Unreachable code: this statement comes after a `return`, \
             `throw`, `break`, or `continue` on the same path",
            span,
            "Remove the dead statements, or move the terminator below them.",
        )
    }

    /// Constant-folded integer expression overflows the declared
    /// slot type. Re-uses E0001 (type mismatch) since the user-
    /// facing error is "this value doesn't fit there".
    pub fn const_int_overflow(value: i64, ty_pretty: &str, span: Span) -> Self {
        Self::with_hint(
            ErrorCode::E0001,
            format!(
                "Constant expression evaluates to {} which overflows type {}",
                value, ty_pretty
            ),
            span,
            "Widen the declared type, or split the expression so each \
             intermediate value fits.",
        )
    }

    /// Create a division-by-zero error (E0019). Emitted when the
    /// right-hand side of `/` or `%` is a literal `0` / `0.0`,
    /// catching the SIGFPE before it reaches LLVM.
    pub fn division_by_zero(span: Span) -> Self {
        Self::with_hint(
            ErrorCode::E0019,
            "Division or modulo by zero",
            span,
            "Replace the literal `0` divisor, or guard the operation with an `if`.",
        )
    }

    /// Create an index-out-of-bounds error (E0293) — the index range
    /// `[lo, hi[` provably exceeds the array length.
    pub fn index_out_of_bounds(lo: i64, hi: i64, len: u64, span: Span) -> Self {
        Self::new(
            ErrorCode::E0293,
            format!(
                "Index out of bounds: range [{}..{}[ exceeds array length {}",
                lo, hi, len,
            ),
            span,
        )
    }

    /// Create a negative-index error (E0294).
    pub fn index_negative(span: Span) -> Self {
        Self::new(ErrorCode::E0294, "Array index is negative", span)
    }

    /// Create an unprovable-index error (E0295) — sema couldn't
    /// determine whether the index is in bounds; the user must
    /// add a guard.
    pub fn index_unprovable(len: u64, span: Span) -> Self {
        Self::with_hint(
            ErrorCode::E0295,
            format!(
                "Cannot prove index is in bounds for array of length {}",
                len,
            ),
            span,
            format!(
                "Wrap the access in `if (i >= 0 && i < {}) {{ … }}` so sema can prove the bound.",
                len,
            ),
        )
    }

    /// Create a `this`-outside-class error (E0001). Emitted by
    /// [`crate::hir_builder::expr::this_expr::check`] when
    /// `ctx.current_class` is `None`.
    pub fn this_outside_class(span: Span) -> Self {
        Self::new(
            ErrorCode::E0001,
            "`this` used outside of a class method",
            span,
        )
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

    /// Create a use-of-consumed-binding error (E0501) — a binding
    /// read after it was passed by `own<T>` to another function.
    pub fn use_after_consume(name: &str, span: Span) -> Self {
        Self::with_hint(
            ErrorCode::E0501,
            format!(
                "Use of '{}' after it was consumed by an `own<T>` argument earlier on this path",
                name
            ),
            span,
            "Move the read above the consuming call, or clone the value before passing it.",
        )
    }

    /// Create an own-from-borrow error (E0504) — passed a binding
    /// the caller only borrowed to a function expecting `own<T>`.
    pub fn own_from_borrow(name: &str, span: Span) -> Self {
        Self::with_hint(
            ErrorCode::E0504,
            format!(
                "Cannot transfer ownership of '{}' to an `own<T>` parameter — \
                 the caller only borrowed it",
                name
            ),
            span,
            "Receive the binding as `own<T>` yourself, or clone before passing.",
        )
    }

    /// Create a conditional-consume error (E0505) — a read past a
    /// branch that consumed the binding on one side but not the other.
    pub fn conditional_consume(name: &str, span: Span) -> Self {
        Self::with_hint(
            ErrorCode::E0505,
            format!(
                "Use of '{}' after a conditional consume — \
                 one branch consumed it, another did not",
                name
            ),
            span,
            "Either consume in both branches, or read before the branch.",
        )
    }

    /// Create a refcount-imbalance error (E0508) — `__retain(x)` and
    /// `__release(x)` counts don't match on `x` along this function.
    pub fn refcount_imbalance(name: &str, retains: usize, releases: usize, span: Span) -> Self {
        Self::with_hint(
            ErrorCode::E0508,
            format!(
                "Refcount imbalance on '{}': {} `__retain` vs {} `__release`",
                name, retains, releases,
            ),
            span,
            "Match every `__retain` with exactly one `__release`.",
        )
    }

    /// Create a use-after-free error (E0506) — a binding read after
    /// `free(x)`. Emitted by the flow-sensitive ownership tracker.
    pub fn use_after_free(name: &str, span: Span) -> Self {
        Self::with_hint(
            ErrorCode::E0506,
            format!(
                "Use of '{}' after free — the binding was dropped earlier on this path",
                name
            ),
            span,
            "Move the read above the `free(...)` call, or rebind the value before reading it.",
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
    pub fn missing_return(fn_name: &str, return_ty: &str, span: Span) -> Self {
        Self::new(
            ErrorCode::E0001,
            format!(
                "Function '{}' with return type '{}' is missing a return statement",
                fn_name, return_ty
            ),
            span,
        )
    }

    /// Create a non-bool condition error (E0001) — `if` / `while` /
    /// `do-while` expects a `bool`. `context` is the control-flow
    /// keyword so the diagnostic reads naturally.
    pub fn non_bool_condition(context: &str, found: &str, span: Span) -> Self {
        Self::new(
            ErrorCode::E0001,
            format!("{} condition must be boolean, got {}", context, found),
            span,
        )
    }

    /// Create a return-type-mismatch error (E0001 variant — the
    /// existing `return_type_mismatch` uses E0009 for bare `return;`
    /// with a missing value; this one is for `return expr` whose
    /// type doesn't match the declared return).
    pub fn return_expr_type_mismatch(expected: &str, found: &str, span: Span) -> Self {
        Self::new(
            ErrorCode::E0001,
            format!(
                "Return type mismatch: expected {}, found {}",
                expected, found
            ),
            span,
        )
    }

    /// `expr as T` where the cast pair isn't one the compiler
    /// supports — e.g. `42 as bool`, `"x" as i32`. Unsupported
    /// pairs are rejected at sema rather than falling through to a
    /// silent LLVM bitcast on mismatched widths.
    pub fn invalid_cast(from: &str, to: &str, span: Span) -> Self {
        Self::new(
            ErrorCode::E0001,
            format!("invalid cast: cannot cast {} to {}", from, to),
            span,
        )
    }

    /// Internal compiler invariant violation — the pre-registration
    /// pass (`RegisterVisitor` / `preregister_ids`) should have
    /// populated a naming table entry before `HirBuilder` tried to
    /// read it, but the entry is missing. Routes through the
    /// diagnostic channel so a tooling change that skips the
    /// pre-pass surfaces a real error instead of a process abort.
    ///
    /// `what` should be a short phrase naming the missing
    /// registration (e.g. `"struct Point"`,
    /// `"impl-block method Foo::bar"`).
    pub fn pre_pass_missing(what: &str, span: Span) -> Self {
        Self::new(
            ErrorCode::E0001,
            format!(
                "internal: pre-registration pass did not register {}; \
                 this is a compiler bug — please report it",
                what
            ),
            span,
        )
    }

    /// HIR shape invariant violated mid-lowering. Routes the
    /// invariant assertion through the diagnostic channel so a
    /// tooling shift that produces an unexpected HIR shape surfaces
    /// as a real error rather than a `panic!()` aborting the
    /// process. Replaces the 20+ in-line `panic!("expected …")`
    /// assertions previously scattered across `escape.rs`,
    /// `expr/{access,allocation,assignment,calls}.rs`, and
    /// `const_fold.rs`.
    ///
    /// `what` should be a short phrase describing what the lowering
    /// step expected (e.g. `"HirType::User after peel"`,
    /// `"trivial-leaf body kind"`).
    pub fn internal_invariant(what: &str, span: Span) -> Self {
        Self::new(
            ErrorCode::E0001,
            format!(
                "internal: HIR invariant violated ({}); \
                 this is a compiler bug — please report it",
                what
            ),
            span,
        )
    }

    /// Create a throw-not-throwable error (E0001) — `throw` expects
    /// a heap reference (typically a `new SomeException(...)`), not
    /// a primitive. Emitted by
    /// [`crate::hir_builder::stmt::exceptions::throw`].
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

    // ──────────────────────────────────────────────────────────────
    // Unique type-mismatch factories — named alternatives to the
    // generic `SemanticError::type_mismatch(format!(...))` so the
    // diagnostic text stays in one place. All share ErrorCode::E0001.

    /// `malloc count must be an integer, got …`
    pub fn malloc_count_not_integer(found: &str, span: Span) -> Self {
        Self::new(
            ErrorCode::E0001,
            format!("malloc count must be an integer, got {}", found),
            span,
        )
    }

    /// `Builtin '{name}' argument type mismatch: expected {exp}, found {got}`
    pub fn builtin_arg_type_mismatch(name: &str, expected: &str, found: &str, span: Span) -> Self {
        Self::new(
            ErrorCode::E0001,
            format!(
                "Builtin '{}' argument type mismatch: expected {}, found {}",
                name, expected, found
            ),
            span,
        )
    }

    /// `Argument type mismatch: expected {exp}, found {got}`
    pub fn argument_type_mismatch(expected: &str, found: &str, span: Span) -> Self {
        Self::new(
            ErrorCode::E0001,
            format!(
                "Argument type mismatch: expected {}, found {}",
                expected, found
            ),
            span,
        )
    }

    /// `Bitwise operator requires integer operands, got … and …`
    pub fn bitwise_non_integer(lhs: &str, rhs: &str, span: Span) -> Self {
        Self::new(
            ErrorCode::E0001,
            format!(
                "Bitwise operator requires integer operands, got {} and {}",
                lhs, rhs
            ),
            span,
        )
    }

    /// `Cannot assign {rhs} to a slot of type {lvty}`
    pub fn assignment_type_mismatch(rhs: &str, lv_ty: &str, span: Span) -> Self {
        Self::new(
            ErrorCode::E0001,
            format!("Cannot assign {} to a slot of type {}", rhs, lv_ty),
            span,
        )
    }

    /// `Arithmetic operator requires numeric operands, got … and …`
    pub fn arithmetic_non_numeric(lhs: &str, rhs: &str, span: Span) -> Self {
        Self::new(
            ErrorCode::E0001,
            format!(
                "Arithmetic operator requires numeric operands, got {} and {}",
                lhs, rhs
            ),
            span,
        )
    }

    /// `Array elements must be homogeneous: first is {a}, found {b}`
    pub fn array_heterogeneous(first: &str, found: &str, span: Span) -> Self {
        Self::new(
            ErrorCode::E0001,
            format!(
                "Array elements must be homogeneous: first is {}, found {}",
                first, found
            ),
            span,
        )
    }

    /// `Array index must be an integer, got …`
    pub fn array_index_not_integer(found: &str, span: Span) -> Self {
        Self::new(
            ErrorCode::E0001,
            format!("Array index must be an integer, got {}", found),
            span,
        )
    }

    /// `T[count]` / `T[count](value)` requires a non-negative integer
    /// literal count.
    pub fn array_repeat_non_const(span: Span) -> Self {
        Self::new(
            ErrorCode::E0001,
            "Array repeat count must be a non-negative integer literal",
            span,
        )
    }

    /// `Ternary branches have incompatible types: {t} vs {e}`
    pub fn ternary_branch_mismatch(then_ty: &str, else_ty: &str, span: Span) -> Self {
        Self::new(
            ErrorCode::E0001,
            format!(
                "Ternary branches have incompatible types: {} vs {}",
                then_ty, else_ty
            ),
            span,
        )
    }

    /// `Match arms must share a type: first is {a}, this arm is {b}`
    pub fn match_arm_mismatch(first: &str, this: &str, span: Span) -> Self {
        Self::new(
            ErrorCode::E0001,
            format!(
                "Match arms must share a type: first is {}, this arm is {}",
                first, this
            ),
            span,
        )
    }

    /// `Logical operator expects a boolean on the {side}, got …`
    pub fn logic_non_bool(side: &str, found: &str, span: Span) -> Self {
        Self::new(
            ErrorCode::E0001,
            format!(
                "Logical operator expects a boolean on the {}, got {}",
                side, found
            ),
            span,
        )
    }

    /// `Comparison operator requires ordered operands, got … and …`
    pub fn comparison_unordered(lhs: &str, rhs: &str, span: Span) -> Self {
        Self::new(
            ErrorCode::E0001,
            format!(
                "Comparison operator requires ordered operands, got {} and {}",
                lhs, rhs
            ),
            span,
        )
    }

    /// `Equality operator operands must be compatible, got … and …`
    pub fn equality_incompatible(lhs: &str, rhs: &str, span: Span) -> Self {
        Self::new(
            ErrorCode::E0001,
            format!(
                "Equality operator operands must be compatible, got {} and {}",
                lhs, rhs
            ),
            span,
        )
    }

    /// `Type mismatch: declared {d}, initializer is {i}` — `let x: T = e`.
    pub fn var_decl_type_mismatch(declared: &str, initializer: &str, span: Span) -> Self {
        Self::new(
            ErrorCode::E0001,
            format!(
                "Type mismatch: declared {}, initializer is {}",
                declared, initializer
            ),
            span,
        )
    }

    /// `Cannot dereference non-pointer type …`
    pub fn deref_non_pointer(found: &str, span: Span) -> Self {
        Self::new(
            ErrorCode::E0001,
            format!("Cannot dereference non-pointer type {}", found),
            span,
        )
    }

    /// `Refcount operations require a shared<T> (HeapShared) operand, got …`
    pub fn refcount_non_shared(found: &str, span: Span) -> Self {
        Self::new(
            ErrorCode::E0001,
            format!(
                "Refcount operations require a `shared<T>` (HeapShared) operand, got {}",
                found
            ),
            span,
        )
    }

    /// `Unary `{op}` cannot be applied to operand of type …`
    pub fn unary_invalid_operand(op: &str, found: &str, span: Span) -> Self {
        Self::new(
            ErrorCode::E0001,
            format!(
                "Unary `{}` cannot be applied to operand of type {}",
                op, found
            ),
            span,
        )
    }

    /// Integer literal value doesn't fit the declared sized
    /// integer type (e.g. `let x : i8 = 1000;`). Sema rejects so
    /// the user sees a span'd diagnostic instead of a silent
    /// codegen-time truncation. Audit P.4 / P-CG-12.
    pub fn int_literal_out_of_range(
        value: i64,
        ty: &axle_hir::HirType,
        range: (i64, i64),
        span: Span,
    ) -> Self {
        // Render the primitive int type by name; sized ints have
        // no field that would need recursion, so a small match
        // suffices and keeps the message free of `{:?}` debug
        // output (audit guard-script).
        let ty_name = match ty {
            axle_hir::HirType::I8 => "i8",
            axle_hir::HirType::I16 => "i16",
            axle_hir::HirType::I32 => "i32",
            axle_hir::HirType::I64 => "i64",
            _ => "<sized int>",
        };
        Self::with_hint(
            ErrorCode::E0001,
            format!(
                "Integer literal `{}` is out of range for `{}` (valid: {}..={})",
                value, ty_name, range.0, range.1
            ),
            span,
            "Use a wider integer type or pick a value within range.",
        )
    }

    /// `for x of <expr>` where `<expr>` is not a `Range<T>` —
    /// iterator-protocol lowering over arbitrary iterables hasn't
    /// shipped yet (Wave 5 of the audit). Until then, only
    /// `for x of (lo..hi)` is supported. Surfaced at sema time so
    /// the error carries the iterable's span instead of being
    /// classified by codegen as a spanless `Unsupported`.
    pub fn for_of_non_range_iterable(found: &str, span: Span) -> Self {
        Self::with_hint(
            ErrorCode::E0001,
            format!(
                "`for … of <expr>` requires a `Range<T>` iterable, got `{}`",
                found
            ),
            span,
            "Iterator-protocol lowering over arbitrary iterables \
             (collections, strings, …) is pending. For now, use a \
             range: `for (x of 0..items.len()) { … }`.",
        )
    }

    // `range_outside_for_of` factory was retired by audit W5.2/W5.3 —
    // bare ranges now lower to a struct value via
    // `axle_codegen::hir_codegen::pending::range_binary`, so the
    // standalone-range rejection no longer fires.

    /// `is / !is can only test against a class or struct type, got …`
    pub fn is_op_non_user_type(found: &str, span: Span) -> Self {
        Self::new(
            ErrorCode::E0001,
            format!(
                "`is` / `!is` can only test against a class or struct type, got {}",
                found
            ),
            span,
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
