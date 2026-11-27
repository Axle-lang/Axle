//! Control-flow diagnostics — break/continue placement, return
//! coverage, condition typing, reachability, throw site validation,
//! `for…of` iterable shape.

use axle_ast::Span;

use crate::error::diag::def_error;
use crate::error::{ErrorCode, SemanticError};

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

    def_error!(
        missing_return(fn_name: &str, return_ty: &str) = E0009,
        "Function '{fn_name}' with return type '{return_ty}' is missing a return statement"
    );

    def_error!(
        use_of_uninitialized_local(name: &str) = E0010,
        "`{name}` is read before it is assigned a value on every path",
        hint = "Give it an initial value at the declaration \
                (`let {name} = …;`) or assign it on all branches before \
                this read."
    );

    def_error!(
        non_bool_condition(context: &str, found: &str) = E0001,
        "{context} condition must be bool, got {found}"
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
        hint = "Use `throw SomeException(...)` — exceptions must be \
                heap-allocated class instances."
    );

    def_error!(
        drop_not_pointer(found: &str) = E0001,
        "`drop` expects a pointer-like operand, got {found}",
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
        "`super(...)` is only valid inside a derived-class method or \
         constructor; current scope: {found}",
        hint = "Move the super-call into a class method body, or remove it \
                from a free function / non-class context."
    );

    def_error!(
        super_in_class_without_base(class: &str) = E0040,
        "`super(...)` in `{class}`, which declares no base class — there is no \
         class above it for the call to reach",
        hint = "Remove the `super(...)` call, or give the class a base: \
                `class {class} : Base`."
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
        "match-arm guard must evaluate to `bool`, got `{found}`",
        hint = "Wrap the guard in an explicit comparison (`x > 0` etc.) \
                so it produces a bool."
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
        string_pattern_on_non_string(scrutinee_ty: &str) = E0001,
        "a string literal pattern cannot match a value of type \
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
        "a range pattern cannot match a value of type `{scrutinee_ty}` — an \
         arm range is two integer comparisons against the scrutinee",
        hint = "Match an integer or `char` scrutinee, or use the literal \
                form the scrutinee's own type takes."
    );

    def_error!(
        range_pattern_bound_not_integer(bound_ty: &str) = E0001,
        "a range pattern bound of type `{bound_ty}` is not an integer — an \
         arm range is two integer comparisons",
        hint = "Use an integer or `char` bound. A floating-point range has \
                no exact comparison an arm can test."
    );

    def_error!(
        range_pattern_bound_mismatch(lo_ty: &str, hi_ty: &str) = E0001,
        "range pattern bounds disagree: lower bound is `{lo_ty}`, upper \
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
        "a variant pattern (`Name::Variant`) matches an enum, but the \
         scrutinee has type `{ty}`",
        hint = "Match a variant only against an enum value; use a literal \
                or struct pattern for other types."
    );

    def_error!(
        unknown_enum_variant(enum_name: &str, variant: &str) = E0001,
        "enum `{enum_name}` has no variant `{variant}`",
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
        "pattern `{enum_name}::{variant}` binds {got} value(s), but the variant \
         has {expected} field(s)",
        hint = "Bind exactly one name per field, or none to ignore the payload."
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
        struct_pattern_scrutinee_is_a_value(actual_ty: &str) = E0776,
        "a struct pattern cannot destructure `{actual_ty}` — a value-type \
         `struct` scrutinee has no pointer for the pattern to read through",
        hint = "Read the fields directly (`v.x`), or match on the `struct`'s \
                fields with an `if` chain."
    );

    def_error!(
        or_pattern_binding() = E0001,
        "an or-pattern branch cannot bind a value — a binding here \
         (including one nested in a variant or struct sub-pattern, e.g. \
         `Some(x) | None`) leaves the local uninitialised on the branches \
         that don't match it",
        hint = "Split the binding into its own arm, or drop it and match \
                the tag alone (`Some(_) | None`)."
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
        match_not_exhaustive_enum(scrutinee_ty: &str, missing: &str) = E0001,
        "match on `{scrutinee_ty}` is not exhaustive — unmatched \
         variant(s): {missing}",
        hint = "Add an arm for each listed variant, or a wildcard `_ => …` \
                to catch the rest."
    );

    def_error!(
        match_not_exhaustive_nullable(scrutinee_ty: &str) = E0001,
        "match on `{scrutinee_ty}` is not exhaustive — the `null` case is \
         unmatched",
        hint = "Add a `null => …` arm, or a wildcard `_ => …` to catch the \
                remaining values."
    );

    def_error!(
        duplicate_match_arm() = E0001,
        "match arm is unreachable — every value it names is already \
         matched by an earlier arm",
        hint = "Remove the duplicate arm, or merge its body into the \
                earlier one that already claims the value."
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
        main_wrong_signature(params: &str, ret: &str) = E0001,
        "`fn main({params}) : {ret}` is not an entry point — `main` takes no \
         parameters and returns `i32` or `void`",
        hint = "Declare `fn main() : i32`. The command line is read through \
                `std::sys::process`: `process::argc()` counts the arguments and \
                `process::argAt(i)` reads one."
    );

    def_error!(
        for_of_range_not_written_in_place() = E0517,
        "`for … of` over a range needs the range written in the loop header",
        hint = "The loop counts between the two bounds it can see, so a range \
                held in a variable has no bounds to count between. Write it in \
                place: `for (i of 0..n) {{ … }}`."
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
        "constructor may leave `{class}.{field} : {ty}` unassigned on a path \
         that completes construction — a non-nullable heap field left unset is \
         zero-initialised to null, and its teardown dereferences that null",
        hint = "Assign `self.{field} = …` on every branch before the \
                constructor returns (or declare the field `T | null` if it is \
                genuinely optional)."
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
