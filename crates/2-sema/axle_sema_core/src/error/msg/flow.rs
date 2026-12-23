//! Control-flow diagnostics — break/continue placement, return
//! coverage, condition typing, reachability, throw site validation,
//! `for…of` iterable shape.

use axle_diagnostics::Span;

use crate::error::diag::def_error;
use crate::error::{ErrorCode, SemanticError};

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
        "The condition of this {context} must be `bool`, but it is `{found}`",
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
        hint = "drop releases a heap allocation you own — the value of a \
                `new T()` / `new T[n]` expression. A `Shared<T>` / `Weak<T>` is \
                released by its refcount when the last reference leaves scope; \
                there is nothing to write."
    );

    def_error!(
        drop_of_nullable(found: &str) = E0001,
        "`drop` cannot release a `{found}`: the value may already be null",
        hint = "A `T | null` is released by assigning `null` to it — the value it \
                held is released and the variable stays usable. Write `x = null;`; \
                `drop` is for a value that is certainly there."
    );

    def_error!(
        drop_of_refcounted_projection() = E0001,
        "`drop` cannot release a field of a `Shared<T>` / `Weak<T>` value",
        hint = "The field belongs to a block every handle reaches, and the block \
                releases it when the last strong reference leaves — a release \
                through one handle is a second release. Reassign the field \
                instead, or recover the value with `unshare` first."
    );

    def_error!(
        super_call_outside_method(found: &str) = E0001,
        "`super(...)` is only valid inside a derived-class method or constructor, \
         but it is used in {found}",
        label = "not inside a derived-class constructor",
        hint = "Move the `super(...)` call into a constructor of a class that extends \
                another, or remove it."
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
        "`super(...)` calls a constructor of `{base}`, and no class from there \
         up the base chain declares one — the only constructor reachable \
         through `super(...)` is one written on the base",
        hint = "Declare a `constructor(...)` on `{base}`, or drop the \
                `super(...)` call: a derived constructor that inherits nothing \
                needs none."
    );

    def_error!(
        match_guard_not_bool(found: &str) = E0001,
        "Match-arm guard must evaluate to `bool`, got `{found}`",
        hint = "Wrap the guard in an explicit comparison (`x > 0` etc.) \
                so it produces a bool."
    );

    def_error!(
        null_pattern_on_non_nullable(scrutinee_ty: &str) = E0001,
        "`null` pattern cannot match a value of type `{scrutinee_ty}` — \
         the scrutinee is non-null by default",
        hint = "Declare the scrutinee as `T | null` so a `null` arm is \
                reachable, or drop the arm if the binding can never be null."
    );

    def_error!(
        string_pattern_on_non_string(scrutinee_ty: &str) = E0001,
        "A string literal pattern cannot match a value of type \
         `{scrutinee_ty}` — the arm compares string content",
        hint = "Match a `string` scrutinee, or use the literal form the \
                scrutinee's own type takes (an integer, a `char` in \
                single quotes, an enum variant)."
    );

    def_error!(
        literal_pattern_kind_mismatch(literal: &str, scrutinee_ty: &str) = E0001,
        "{literal} pattern cannot match a value of type `{scrutinee_ty}`",
        hint = "A literal arm compares the scrutinee with a value of its own kind: \
                an integer literal for an integer, `'c'` for a `char`, `true` / \
                `false` for a `bool`. Match a `T | null` with `null =>` first, then \
                bind the value (`v =>`) and compare it."
    );

    def_error!(
        pattern_form_unsupported(what: &str) = E0001,
        "{what} cannot be a `match` pattern",
        hint = "Use a literal of the scrutinee's kind, a range, a binding or an \
                enum variant, and compare anything else in the arm's body."
    );

    def_error!(
        range_pattern_on_non_integer(scrutinee_ty: &str) = E0001,
        "A range pattern cannot match a value of type `{scrutinee_ty}` — an \
         arm range is two integer comparisons against the scrutinee",
        hint = "Match an integer or `char` scrutinee, or use the literal \
                form the scrutinee's own type takes."
    );

    def_error!(
        range_pattern_bound_not_integer(bound_ty: &str) = E0001,
        "A range pattern bound of type `{bound_ty}` is not an integer — an \
         arm range is two integer comparisons",
        hint = "Use an integer or `char` bound. A floating-point range has \
                no exact comparison an arm can test."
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
        "`enum {enum_name} : {ty}` — the backing type must be a signed \
         integer (`i8`, `i16`, `i32`, `i64`)",
        hint = "Drop the annotation to default to `i32`, or name a signed \
                integer type wide enough for the discriminants."
    );

    def_error!(
        enum_discriminant_not_const(enum_name: &str, variant: &str) = E0001,
        "`{enum_name}::{variant} = …` — an enum discriminant must be a \
         constant integer expression",
        hint = "Use an integer literal or a constant fold of literals \
                (`5`, `1 << 4`); a value that depends on a binding or a \
                call can't be a compile-time tag."
    );

    def_error!(
        enum_discriminant_out_of_range(enum_name: &str, variant: &str, value: i128, backing: &str) = E0001,
        "`{enum_name}::{variant} = {value}` does not fit the backing type \
         `{backing}`",
        hint = "Widen the backing type (`enum {enum_name} : i64`) or pick a \
                discriminant inside its range."
    );

    def_error!(
        duplicate_enum_discriminant(enum_name: &str, variant: &str, previous: &str, value: i128) = E0001,
        "`{enum_name}::{variant}` reuses discriminant `{value}`, already \
         assigned to `{enum_name}::{previous}`",
        hint = "Two variants with the same tag are indistinguishable at \
                runtime — give one an explicit, distinct discriminant."
    );

    def_error!(
        variant_pattern_on_non_enum(ty: &str) = E0001,
        "A variant pattern (`Name::Variant`) matches an enum, but the \
         scrutinee has type `{ty}`",
        hint = "Match a variant only against an enum value; use a literal \
                or struct pattern for other types."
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
        "`{enum_name}::{variant}` carries a `{ty}` payload; a scalar, a \
         payload-free `enum`, `string`, owning object, `Shared`/`Weak` \
         reference, or dynamic array payload is supported",
        hint = "Use a scalar (`i*` / `f*` / `bool` / `char`), an `enum` whose \
                variants carry no fields, a `string`, an owning object, a \
                `Shared<T>` / `Weak<T>`, or a dynamic `T[]`; a static `T[N]`, \
                tuple, vector, or payload-bearing `enum` is not."
    );

    def_error!(
        enum_ctor_arity(enum_name: &str, variant: &str, expected: usize, got: usize) = E0001,
        "`{enum_name}::{variant}` takes {expected} payload value(s), but {got} \
         were given",
        hint = "Pass exactly one argument per declared field of the variant."
    );

    def_error!(
        enum_ctor_arg_type(enum_name: &str, variant: &str, expected: &str, got: &str) = E0001,
        "`{enum_name}::{variant}` payload expects `{expected}`, but got `{got}`",
        hint = "Convert the argument to the variant's declared field type."
    );

    def_error!(
        variant_pattern_arity(enum_name: &str, variant: &str, expected: usize, got: usize) = E0001,
        "Pattern `{enum_name}::{variant}` binds {got} value(s), but the variant \
         has {expected} field(s)",
        hint = "Bind exactly one name per field, or none to ignore the payload."
    );

    def_error!(
        struct_pattern_unknown_type(name: &str) = E0014,
        "Unknown type `{name}` in struct pattern",
        hint = "Struct patterns destructure a known class — declare the \
                type or import it before matching on `Name {{ … }}`."
    );

    def_error!(
        struct_pattern_type_mismatch(pattern_ty: &str, actual_ty: &str) = E0001,
        "Struct pattern `{pattern_ty} {{ … }}` cannot match a value of \
         type `{actual_ty}`",
        hint = "The scrutinee's static type must match the pattern's \
                class — there is no runtime downcast."
    );

    def_error!(
        struct_pattern_scrutinee_is_a_value(actual_ty: &str) = E0776,
        "A struct pattern cannot destructure `{actual_ty}` — a value-type \
         `struct` scrutinee has no pointer for the pattern to read through",
        hint = "Read the fields directly (`v.x`), or match on the `struct`'s \
                fields with an `if` chain."
    );

    def_error!(
        or_pattern_binding() = E0001,
        "An or-pattern branch cannot bind a value — a binding here \
         (including one nested in a variant or struct sub-pattern, e.g. \
         `Some(x) | None`) leaves the local uninitialised on the branches \
         that don't match it",
        hint = "Split the binding into its own arm, or drop it and match \
                the tag alone (`Some(_) | None`)."
    );

    def_error!(
        match_not_exhaustive(scrutinee_ty: &str) = E0001,
        "This `match` on `{scrutinee_ty}` does not cover every value",
        label = "arms do not cover every value",
        hint = "Add a wildcard arm `_ => …` or, for `bool`, list both \
                `true` and `false`. Sema can only prove exhaustiveness \
                for `bool`; other types always require an irrefutable \
                arm."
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
        "`??` right-hand side must produce `{expected}`, got `{actual}`",
        hint = "The fallback expression must be assignable to the \
                non-null inner type of the left-hand side."
    );

    def_error!(
        no_main_function() = E0001,
        "This program has no `main` function; every program declares \
         a top-level `fn main(): i32` or `fn main(): void`",
        hint = "Add `fn main(): i32 {{ return 0; }}` at the top level. \
                The entry file of a program is the one that holds `main`."
    );

    def_error!(
        main_wrong_signature(params: &str, ret: &str) = E0001,
        "`fn main({params}) : {ret}` is not an entry point — `main` takes no \
         parameters and returns `i32` or `void`",
        hint = "Declare `fn main() : i32`. The command line is read through \
                `std::sys::process`: `process::argc()` counts the arguments and \
                `process::argAt(i)` reads one."
    );

    def_error!(
        for_of_non_range_iterable(found: &str) = E0517,
        "`for … of <expr>` iterates a range, an array, or a type with an \
         iteration protocol, and `{found}` is none of them",
        hint = "Arrays (`T[N]`, `T[]`) iterate directly, and so does any class \
                that declares `hasNext() : bool` with `next() : T` (an \
                `Iterator<T>`) or `nextSlot(start : i64) : i64` with \
                `elementAt(slot : i64) : T` (an `Iterable<T>`). A `T | null` \
                iterable must be narrowed first; a string, or a buffer held \
                through a plain pointer, needs the index form: \
                `for (i of 0..items.length) {{ … }}`."
    );

    def_error!(
        ctor_field_maybe_uninitialized(class: &str, field: &str, ty: &str) = E0740,
        "Constructor may leave `{class}.{field} : {ty}` unassigned on a path \
         that completes construction",
        label = "this path ends without assigning `{field}`",
        hint = "A heap field that is never assigned stays null, and releasing it \
                when the object is destroyed would crash. Assign `self.{field} = …` \
                on every branch before the constructor returns, or declare the \
                field `T | null` if it is genuinely optional."
    );

    def_error!(
        ctor_missing_super_call(class: &str, base: &str) = E0777,
        "`{class}` may complete construction without ever calling a `{base}` \
         constructor — the object is allocated zeroed, so the inherited half of \
         it keeps those zero bytes and every inherited field reads as 0 / null",
        hint = "Call `super(…)` on every path that completes the constructor, \
                matching a `{base}` constructor by its arguments."
    );

    def_error!(
        class_field_never_initialised(class: &str, field: &str, ty: &str) = E0740,
        "`{class}` declares no constructor, so `{class}.{field} : {ty}` is never \
         assigned — a non-nullable heap field left unset is zero-initialised to \
         null, and its teardown dereferences that null",
        hint = "Give `{class}` a constructor that assigns `self.{field} = …` \
                (or declare the field `T | null` if it is genuinely optional)."
    );

    def_error!(
        for_of_range_must_be_integer(found: &str) = E0518,
        "`for … of` over a range requires an integer element type, got `{found}`",
        hint = "Loop induction over a range steps by 1 and is carried in \
                an integer register. Iterate an integer range \
                (`for (i of 0..10) {{ … }}`) instead of a floating-point \
                one."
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
            assert!(hint.contains("T | null"), "{hint}");
            assert!(!hint.contains("Nullable<"), "{hint}");
        }
    }
}
