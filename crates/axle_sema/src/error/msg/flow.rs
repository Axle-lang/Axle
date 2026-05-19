//! Control-flow diagnostics — break/continue placement, return
//! coverage, condition typing, reachability, throw site validation,
//! `for…of` iterable shape.

use crate::error::diag::def_error;
use crate::error::{ErrorCode, SemanticError};
use axle_ast::Span;
use std::fmt;

impl SemanticError {
    /// `break` outside any loop frame.
    pub fn break_outside_loop(span: Span) -> Self {
        Self::new(ErrorCode::E0008, "break outside loop", span)
    }

    /// `continue` outside any loop frame.
    pub fn continue_outside_loop(span: Span) -> Self {
        Self::new(ErrorCode::E0013, "continue outside loop", span)
    }

    /// Bare `return;` in a function whose declared return type is
    /// non-Unit.
    pub fn missing_return_value(span: Span) -> Self {
        Self::new(ErrorCode::E0009, "Missing return value", span)
    }

    /// Bare `return;` whose enclosing function declares a non-Unit
    /// return type but the caller passed `expected/found` for a
    /// richer message.
    pub fn return_type_mismatch(
        expected: impl fmt::Display,
        found: impl fmt::Display,
        span: Span,
    ) -> Self {
        Self::new(
            ErrorCode::E0009,
            format!("Return type mismatch: expected {expected}, found {found}"),
            span,
        )
    }

    def_error!(
        missing_return(fn_name: &str, return_ty: &str) = E0001,
        "Function '{fn_name}' with return type '{return_ty}' is missing a return statement"
    );

    def_error!(
        non_bool_condition(context: &str, found: &str) = E0001,
        "{context} condition must be boolean, got {found}"
    );

    /// Statement appears after an unconditional terminator on the
    /// same path — it can never execute.
    pub fn unreachable_code(span: Span) -> Self {
        Self::with_hint(
            ErrorCode::E0021,
            "Unreachable code: this statement comes after a `return`, \
             `throw`, `break`, or `continue` on the same path",
            span,
            "Remove the dead statements, or move the terminator below them.",
        )
    }

    def_error!(
        throw_not_throwable(found: &str) = E0001,
        "`throw` expects a throwable object (heap reference), got {found}",
        hint = "Use `throw new SomeException(...)` — exceptions must be \
                heap-allocated class instances."
    );

    def_error!(
        free_not_pointer(found: &str) = E0001,
        "`free(...)` expects a pointer-like operand, got {found}",
        hint = "free() releases a heap allocation — pass the value of \
                a `new T()` / `malloc(…)` expression, not a primitive."
    );

    def_error!(
        super_call_outside_method(found: &str) = E0001,
        "`super(...)` is only valid inside a derived-class method or \
         constructor; current scope: {found}",
        hint = "Move the super-call into a class method body, or remove it \
                from a free function / non-class context."
    );

    def_error!(
        match_guard_not_bool(found: &str) = E0001,
        "match-arm guard must evaluate to `bool`, got `{found}`",
        hint = "Wrap the guard in an explicit comparison (`x > 0` etc.) \
                so it produces a boolean."
    );

    def_error!(
        null_pattern_on_non_nullable(scrutinee_ty: &str) = E0001,
        "`null` pattern cannot match a value of type `{scrutinee_ty}` — \
         the scrutinee is non-null by default",
        hint = "Declare the scrutinee as `T | null` (the explicit \
                `Nullable<T>` form) so a `null` arm is reachable, or \
                drop the arm if the binding can never be null."
    );

    def_error!(
        vectorize_width_unsupported(width: u32, max: u32) = E0001,
        "`@vectorize(width: {width})` exceeds the target's maximum lane \
         count (max {max})",
        hint = "Drop the explicit width to let LLVM pick a supported \
                lane count, lower the width to one the target executes, \
                or pass `--target` for a triple whose feature set covers \
                the requested width."
    );

    def_error!(
        enum_variant_ctor_unsupported(enum_name: &str, variant: &str) = E0001,
        "`{enum_name}::{variant}(…)` — enum-variant constructors with \
         payload data are not yet lowered. Today only nullary variants \
         (`{enum_name}::{variant}` without parentheses) reach codegen as \
         tag indices.",
        hint = "Drop the payload arguments to use the variant as a bare \
                tag, or wait for the enum-with-data feature to ship the \
                boxed-payload representation."
    );

    def_error!(
        struct_pattern_unknown_type(name: &str) = E0014,
        "unknown type `{name}` in struct pattern",
        hint = "Struct patterns destructure a known class — declare the \
                type or import it before matching on `Name {{ … }}`."
    );

    def_error!(
        struct_pattern_type_mismatch(pattern_ty: &str, actual_ty: &str) = E0001,
        "struct pattern `{pattern_ty} {{ … }}` cannot match a value of \
         type `{actual_ty}`",
        hint = "The scrutinee's static type must match the pattern's \
                class — there is no runtime downcast."
    );

    def_error!(
        match_not_exhaustive(scrutinee_ty: &str) = E0001,
        "match on `{scrutinee_ty}` is not exhaustive — at least one \
         value can fall through every arm",
        hint = "Add a wildcard arm `_ => …` or, for `bool`, list both \
                `true` and `false`. Sema can only prove exhaustiveness \
                for `bool`; other types always require an irrefutable \
                arm."
    );

    def_error!(
        unreachable_match_arm() = E0001,
        "match arm is unreachable — a previous unguarded irrefutable \
         arm (`_` or bare binding) already covers every value",
        hint = "Reorder so the catch-all arm is last, or drop this \
                arm if the prior wildcard was intentional."
    );

    def_error!(
        null_coalesce_lhs_not_nullable(found: &str) = E0001,
        "`??` left-hand side must be a nullable / pointer-like type, got `{found}`",
        hint = "`??` returns the right-hand expression when the left \
                is null. Wrap the left in `Nullable<T>` or use a \
                conditional if the value can never be null."
    );

    def_error!(
        null_coalesce_rhs_mismatch(expected: &str, actual: &str) = E0001,
        "`??` right-hand side must produce `{expected}`, got `{actual}`",
        hint = "The fallback expression must be assignable to the \
                non-null inner type of the left-hand side."
    );

    def_error!(
        no_main_function() = E0001,
        "no `main` function defined — every Axle program must declare \
         a top-level `fn main(): i32` or `fn main(): void`",
        hint = "Add `fn main(): i32 {{ return 0; }}` at the top level. \
                Library / multi-file compilation isn't supported yet — \
                each source must be self-contained and provide its own \
                entry point."
    );

    def_error!(
        for_of_non_range_iterable(found: &str) = E0517,
        "`for … of <expr>` requires a `Range<T>` iterable, got `{found}`",
        hint = "Iterator-protocol lowering over arbitrary iterables \
                (collections, strings, …) is pending. For now, use a \
                range: `for (x of 0..items.len()) {{ … }}`."
    );
}
