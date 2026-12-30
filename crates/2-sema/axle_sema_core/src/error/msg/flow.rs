//! Control-flow diagnostics — break/continue placement, return
//! coverage, condition typing, reachability, throw site validation,
//! `for…of` iterable shape.

use axle_diagnostics::Span;

use crate::error::diag::def_error;
use crate::error::{ErrorCode, SemanticError};

use super::access::counted;

impl SemanticError {
    /// `break` outside any loop frame.
    pub fn break_outside_loop(span: Span) -> Self {
        Self::new(ErrorCode::E0008, "`break` is used outside a loop", span)
            .with_primary_label("no loop encloses this `break`")
            .with_hint("Move the `break` inside a `while`, `do` or `for` loop, or remove it.")
    }

    /// `continue` outside any loop frame.
    pub fn continue_outside_loop(span: Span) -> Self {
        Self::new(ErrorCode::E0013, "`continue` is used outside a loop", span)
            .with_primary_label("no loop encloses this `continue`")
            .with_hint("Move the `continue` inside a `while`, `do` or `for` loop, or remove it.")
    }

    /// Bare `return;` in a function whose declared return type is
    /// non-Unit.
    pub fn missing_return_value(span: Span) -> Self {
        Self::new(
            ErrorCode::E0009,
            "`return;` gives no value, but this function declares a return type",
            span,
        )
        .with_primary_label("this `return` has no value")
        .with_hint("Return a value of the declared type, for example `return 0;`.")
    }

    def_error!(
        missing_return(fn_name: &str, return_ty: &str) = E0009,
        "Function `{fn_name}` returns `{return_ty}`, but a path reaches its end without a `return`",
        label = "the body can end here",
        hint = "Add `return <value>;` of type `{return_ty}` before the closing brace, \
                on every path that can reach it."
    );

    def_error!(
        use_of_uninitialized_local(name: &str) = E0010,
        "`{name}` is read before it is assigned a value on every path",
        label = "read while still unassigned",
        hint = "Give it an initial value at the declaration \
                (`let {name} = …;`) or assign it on all branches before \
                this read."
    );

    def_error!(
        non_bool_condition(context: &str, found: &str) = E0001,
        "The condition of this `{context}` must be `bool`, but it is `{found}`",
        label = "not a `bool`",
        hint = "Compare the value explicitly, for example `x != 0`."
    );

    /// Statement appears after an unconditional terminator on the
    /// same path — it can never execute.
    pub fn unreachable_code(span: Span) -> Self {
        Self::new(
            ErrorCode::E0021,
            "This statement can never run: it follows a `return`, `throw`, `break` or `continue`",
            span,
        )
        .with_primary_label("never reached")
        .with_hint("Remove the dead statements, or move the terminator below them.")
    }

    def_error!(
        throw_not_throwable(found: &str) = E0001,
        "`throw` needs an exception object, but this value is `{found}`",
        label = "not an exception object",
        hint = "Use `throw SomeException(...)` — exceptions must be \
                heap-allocated class instances."
    );

    def_error!(
        drop_not_pointer(found: &str) = E0001,
        "`drop` needs an owned object, but this value is `{found}`",
        label = "not an owned object",
        hint = "Remove the `drop`: it ends the life of a value made with `new`. A \
                `Shared<T>` or a `Weak<T>` is released by itself when its last handle \
                goes, and any other value at the end of its scope."
    );

    def_error!(
        drop_of_nullable(found: &str) = E0001,
        "`drop` cannot release a `{found}`, because it may be `null`",
        hint = "Write `x = null;`: it releases the object if there is one, and `x` can be \
                used again. `drop` is for a value that is certainly there."
    );

    def_error!(
        drop_of_refcounted_projection() = E0001,
        "`drop` cannot release a field of an object held by a `Shared<T>` or a `Weak<T>`",
        hint = "Remove the `drop`: the object releases its field when its last handle \
                goes, so this would release it twice. Assign a new value to replace the \
                field now, or take the object back with `unshare` first."
    );

    def_error!(
        super_call_outside_method(found: &str) = E0001,
        "`super(...)` belongs in the constructor of a class that extends another, but it \
         is used in {found}",
        label = "not inside a derived-class constructor",
        hint = "Move the call into such a constructor, or remove it."
    );

    def_error!(
        super_in_class_without_base(class: &str) = E0040,
        "`super(...)` in `{class}`, which declares no base class, has no class above \
         it to call",
        label = "no base class to call",
        hint = "Remove the `super(...)` call, or give the class a base: \
                `class {class} extends Base`."
    );

    def_error!(
        super_base_has_no_constructor(base: &str) = E0041,
        "`super(...)` has no constructor to call: neither `{base}` nor a class above it \
         declares one",
        hint = "Remove the `super(...)` call, which is not needed when no base class has \
                a constructor, or declare a constructor `{base}(…)` in `{base}`."
    );

    def_error!(
        match_guard_not_bool(found: &str) = E0001,
        "The guard of this `match` arm must be `bool`, but it is `{found}`",
        hint = "Write a comparison, for example `x if x > 0 => …`."
    );

    def_error!(
        null_pattern_on_non_nullable(scrutinee_ty: &str) = E0001,
        "This value is a `{scrutinee_ty}`, which is never `null`, so a `null` arm cannot \
         match it",
        hint = "Remove the `null` arm, or declare the value `{scrutinee_ty} | null` if it \
                can be absent."
    );

    def_error!(
        string_pattern_on_non_string(scrutinee_ty: &str) = E0001,
        "A string pattern cannot match a value of type `{scrutinee_ty}`",
        hint = "Write the pattern in the form of the value: `1` for an integer, `'c'` for \
                a `char`, `Name::Variant` for an enum."
    );

    def_error!(
        literal_pattern_kind_mismatch(literal: &str, scrutinee_ty: &str) = E0001,
        "{literal} pattern cannot match a value of type `{scrutinee_ty}`",
        hint = "Write a literal of the matched value's type: `1` for an integer, `'c'` \
                for a `char`, `true` or `false` for a `bool`. Match a `T | null` with \
                `null =>` first, then bind the value (`v =>`) and compare it."
    );

    def_error!(
        pattern_form_unsupported(what: &str) = E0001,
        "{what} cannot be a `match` pattern",
        hint = "Use a literal, a range, a name or an enum variant as the pattern, and \
                compare anything else in the arm's body."
    );

    def_error!(
        range_pattern_on_non_integer(scrutinee_ty: &str) = E0001,
        "A range pattern matches an integer or a `char`, but this value is `{scrutinee_ty}`",
        hint = "Bind the value and compare it: `v => {{ if (v >= low && v < high) {{ … }} }}`."
    );

    def_error!(
        range_pattern_bound_not_integer(bound_ty: &str) = E0001,
        "The bound of a range pattern must be an integer or a `char`, but it is `{bound_ty}`",
        hint = "Write an integer or a `char` bound, such as `0..=9`. Bind a decimal \
                number and compare it in the body of the arm."
    );

    def_error!(
        range_pattern_bound_mismatch(lo_ty: &str, hi_ty: &str) = E0001,
        "Range pattern bounds disagree: lower bound is `{lo_ty}`, upper \
         bound is `{hi_ty}`",
        hint = "Write both bounds in the same form — two character \
                literals (`'a'..='z'`) or two numbers (`0..=9`)."
    );

    def_error!(
        enum_backing_not_integer(enum_name: &str, ty: &str) = E0001,
        "The representation of `{enum_name}` must be a signed integer, but it is `{ty}`",
        hint = "Write `enum {enum_name} as i32` (or `i8`, `i16`, `i64`), wide enough for \
                the values of its variants, or drop the `as` clause to use `i32`."
    );

    def_error!(
        enum_discriminant_not_const(enum_name: &str, variant: &str) = E0001,
        "The value of `{enum_name}::{variant}` must be a constant integer",
        hint = "Write a literal or an operation on literals, such as `5` or `1 << 4`. A \
                variable or a call has no value at compile time, and an operation too large \
                to compute has none either."
    );

    def_error!(
        enum_discriminant_out_of_range(enum_name: &str, variant: &str, value: i128, backing: &str) = E0001,
        "`{enum_name}::{variant} = {value}` does not fit in `{backing}`, the \
         representation of the enum",
        hint = "Write a smaller value, or a wider representation: `enum {enum_name} as i64`."
    );

    def_error!(
        duplicate_enum_discriminant(enum_name: &str, variant: &str, previous: &str, value: i128) = E0001,
        "`{enum_name}::{variant}` has the value {value}, which `{enum_name}::{previous}` \
         already has",
        hint = "Give `{variant}` a value no other variant has: with the same value, the \
                program could not tell the two apart."
    );

    def_error!(
        variant_pattern_on_non_enum(ty: &str) = E0001,
        "`Name::Variant` matches an enum, but this value is `{ty}`",
        hint = "Use a literal or a name as the pattern, or match on an enum value."
    );

    def_error!(
        unknown_enum_variant(enum_name: &str, variant: &str) = E0001,
        "Enum `{enum_name}` has no variant `{variant}`",
        label = "no such variant",
        hint = "Check the spelling against the enum declaration; variant \
                names are case-sensitive."
    );

    def_error!(
        enum_payload_unsupported(enum_name: &str, variant: &str, ty: &str) = E0001,
        "`{enum_name}::{variant}` cannot carry a `{ty}`",
        hint = "Carry a number, `bool`, `char`, `string`, an object, a `Shared<T>`, a \
                `Weak<T>`, a `T[]` or an enum without payloads. A `T[N]`, a tuple, a \
                vector or an enum with payloads must go in a field of a class: carry the \
                object."
    );

    /// E0001: a variant built with another number of values than it carries.
    pub fn enum_ctor_arity(
        enum_name: &str,
        variant: &str,
        expected: usize,
        got: usize,
        span: Span,
    ) -> Self {
        Self::new(
            ErrorCode::E0001,
            format!(
                "`{enum_name}::{variant}` carries {}, but this passes {got}",
                counted(expected, "value")
            ),
            span,
        )
        .with_hint(format!(
            "Write one value for each type in the declaration of `{variant}`."
        ))
    }

    def_error!(
        enum_ctor_arg_type(enum_name: &str, variant: &str, expected: &str, got: &str) = E0001,
        "`{enum_name}::{variant}` carries a `{expected}`, but this value is `{got}`",
        hint = "Pass a value of type `{expected}`."
    );

    /// E0001: a pattern that names another number of values than the variant carries.
    pub fn variant_pattern_arity(
        enum_name: &str,
        variant: &str,
        expected: usize,
        got: usize,
        span: Span,
    ) -> Self {
        Self::new(
            ErrorCode::E0001,
            format!(
                "`{enum_name}::{variant}` carries {}, but this pattern names {got}",
                counted(expected, "value")
            ),
            span,
        )
        .with_hint("Write one name for each value, or none to ignore them all.")
    }

    def_error!(
        struct_pattern_unknown_type(name: &str) = E0014,
        "Unknown type `{name}` in a struct pattern",
        hint = "Check the spelling of `{name}`, or import the module that declares it."
    );

    def_error!(
        struct_pattern_type_mismatch(pattern_ty: &str, actual_ty: &str) = E0001,
        "The pattern `{pattern_ty} {{ … }}` cannot match a value of type `{actual_ty}`",
        hint = "Write the pattern with the type of the value, `{actual_ty} {{ … }}`. A \
                pattern does not test for a subclass: use `if (x is {pattern_ty}) {{ … }}` \
                for that."
    );

    def_error!(
        struct_pattern_scrutinee_is_a_value(actual_ty: &str) = E0776,
        "A `{{ … }}` pattern takes an object apart, and `{actual_ty}` is a struct",
        hint = "Read the fields directly (`v.x`), or match on the `struct`'s \
                fields with an `if` chain."
    );

    def_error!(
        or_pattern_binding() = E0001,
        "A name cannot be bound inside an `a | b` pattern, because the other side would \
         leave it without a value",
        hint = "Write one arm for each side, or ignore the value with `_`: `Some(_) | None`."
    );

    def_error!(
        match_not_exhaustive(scrutinee_ty: &str) = E0001,
        "This `match` on `{scrutinee_ty}` does not cover every value",
        label = "arms do not cover every value",
        hint = "Add a last arm `_ => …` for the remaining values. A `bool` may list \
                `true` and `false` instead."
    );

    def_error!(
        match_not_exhaustive_enum(scrutinee_ty: &str, missing: &str) = E0001,
        "This `match` on `{scrutinee_ty}` does not cover every variant; missing: {missing}",
        label = "arms do not cover every variant",
        hint = "Add an arm for each listed variant, or a wildcard `_ => …` \
                to catch the rest."
    );

    def_error!(
        match_not_exhaustive_nullable(scrutinee_ty: &str) = E0001,
        "This `match` on `{scrutinee_ty}` does not cover the `null` case",
        label = "no arm for `null`",
        hint = "Add a `null => …` arm, or a wildcard `_ => …` to catch the \
                remaining values."
    );

    def_error!(
        duplicate_match_arm() = E0001,
        "This `match` arm can never run: an earlier arm already matches every value it names",
        label = "already matched above",
        hint = "Remove the duplicate arm, or merge its body into the \
                earlier one that already claims the value."
    );

    def_error!(
        unreachable_match_arm() = E0001,
        "This `match` arm can never run: an earlier unguarded `_` or name arm matches every value",
        label = "covered by the arm above",
        hint = "Move the catch-all arm `_ => …` to the end, or remove this \
                arm if the earlier catch-all is intended."
    );

    def_error!(
        null_coalesce_lhs_not_nullable(found: &str) = E0001,
        "`??` left-hand side must be a nullable / pointer-like type, got `{found}`",
        hint = "`??` returns the right-hand expression when the left \
                is null. Declare the left as `T | null`, or use a \
                conditional if the value can never be null."
    );

    def_error!(
        null_coalesce_rhs_mismatch(expected: &str, actual: &str) = E0001,
        "The fallback of this `??` must be `{expected}`, but it is `{actual}`",
        hint = "Write a fallback of type `{expected}`: it takes the place of the value on \
                the left when that one is `null`."
    );

    def_error!(
        no_main_function() = E0001,
        "This program has no `main` function",
        hint = "Add `fn main() : i32 {{ return 0; }}` at the top level of the entry file."
    );

    def_error!(
        main_wrong_signature(params: &str, ret: &str) = E0001,
        "`main` takes no parameters and returns `i32` or `void`, but this one is `fn \
         main({params}) : {ret}`",
        hint = "Write `fn main() : i32`. Read the command line with `process::argc()` and \
                `process::argAt(i)`, from `std::sys::process`."
    );

    def_error!(
        for_of_non_range_iterable(found: &str) = E0517,
        "`for … of` cannot iterate over `{found}`",
        hint = "It iterates over a range (`0..10`), an array, a class with `hasNext() : bool` and \
                `next() : T` (an `Iterator<T>`), or one with `nextSlot(start : i64) : i64` \
                and `elementAt(slot : i64) : T` (an `Iterable<T>`). Check a `T | null` for \
                `null` first. Read a `string` or a `ptr<T>` by index: `for (i of \
                0..s.length) {{ … }}`."
    );

    def_error!(
        ctor_field_maybe_uninitialized(class: &str, field: &str, ty: &str) = E0740,
        "The constructor of `{class}` can end without giving a value to `{field} : {ty}`",
        label = "this path ends without assigning `{field}`",
        hint = "Write `self.{field} = …` on every path before the constructor ends, or \
                declare the field `{ty} | null` if it can be absent. Without a value it \
                would be `null`, and using it would crash."
    );

    def_error!(
        ctor_missing_super_call(class: &str, base: &str) = E0777,
        "The constructor of `{class}` can end without calling `super(…)`, so the fields \
         of `{base}` have no value",
        hint = "Call `super(…)` on every path, with the arguments of a `{base}` \
                constructor. Without it, every field of `{base}` would stay 0 or `null`."
    );

    def_error!(
        class_field_never_initialised(class: &str, field: &str, ty: &str) = E0740,
        "`{class}` has no constructor, so its field `{field} : {ty}` never gets a value",
        hint = "Add a constructor `{class}(…)` that writes `self.{field} = …`, or declare \
                the field `{ty} | null` if it can be absent. Without a value it would be \
                `null`, and using it would crash."
    );

    def_error!(
        for_of_range_must_be_integer(found: &str) = E0518,
        "A `for … of` range must be made of integers, but this one is made of `{found}`",
        hint = "Count with integers and compute the other value in the body: `for (i of \
                0..10) {{ let x = i as f64 * 0.5; }}`."
    );
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;

    use super::*;

    /// The language writes a nullable type `T | null`; a hint naming the
    /// internal `Nullable<T>` sends the reader to a spelling that does not parse.
    #[test]
    fn test_null_hints_name_the_written_form_not_the_internal_one() {
        let span = Span::new(0, 1);
        let hints = [
            SemanticError::null_pattern_on_non_nullable("i32", span).hint,
            SemanticError::null_coalesce_lhs_not_nullable("i32", span).hint,
        ];
        for hint in hints {
            let hint = hint.expect("both null diagnostics carry a hint");
            assert!(hint.contains(" | null"), "{hint}");
            assert!(!hint.contains("Nullable<"), "{hint}");
        }
    }
}
