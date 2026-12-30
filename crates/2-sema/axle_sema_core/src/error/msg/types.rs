//! Type-mismatch family — the bulk of E0001 diagnostics.

use axle_diagnostics::Span;

use crate::error::diag::def_error;
use crate::error::{ErrorCode, SemanticError};

use super::access::counted;

impl SemanticError {
    /// Generic "expected X, got Y" used by callers that compose
    /// their own message; prefer one of the named factories below
    /// when it fits.
    pub fn type_mismatch(message: impl Into<String>, span: Span) -> Self {
        Self::new(ErrorCode::E0001, message, span)
    }

    /// E0001 — class base reference is not a named type (trait /
    /// class). Raised by `type_def::class_inherit::resolve_inherited_type`.
    pub fn class_base_not_named(span: Span) -> Self {
        Self::new(
            ErrorCode::E0001,
            "The base of this class must be a named trait or class",
            span,
        )
        .with_primary_label("not a named trait or class")
        .with_hint("Name the class to extend, for example `class Dog extends Animal`.")
    }

    /// E0001 — a SIMD vector lane type is not a numeric primitive.
    /// Raised by `types::resolve_type` on the `Vec<elem, lanes>` form.
    pub fn simd_lane_not_numeric(span: Span) -> Self {
        Self::new(
            ErrorCode::E0001,
            "A SIMD vector lane must be a numeric type: `i8` to `i64`, `f32` or `f64`",
            span,
        )
        .with_primary_label("not a numeric type")
        .with_hint("Write the lane as one of those, for example `Vec<f32, 8>`.")
    }

    def_error!(
        undefined_type(type_name: &str) = E0014,
        "Unknown type `{type_name}`",
        label = "no type of this name is in scope",
        hint = "Declare `{type_name}` with `class` or `struct`, or import the module that defines it."
    );
    def_error!(
        deref_non_pointer(found: &str) = E0001,
        "Cannot dereference `{found}`: only a pointer can be dereferenced",
        label = "`{found}` is not a pointer",
        hint = "Remove the `*`, or dereference a value whose type is a pointer."
    );
    def_error!(
        var_decl_type_mismatch(declared: &str, initializer: &str) = E0001,
        "This initializer is `{initializer}`, but the variable is declared `{declared}`",
        label = "value written here",
        hint = "Declare the variable as `{initializer}`, or write a value of type `{declared}`."
    );

    def_error!(
        nullable_owning_value_type(ty: &str) = E0001,
        "`{ty} | null` is not supported: `{ty}` is a struct or an enum that owns memory",
        hint = "A struct or an enum that holds a `string`, an array, an object or a \
                handle cannot be `null`. Declare `{ty}` as a `class`, which can."
    );
    def_error!(
        return_expr_type_mismatch(expected: &str, found: &str) = E0001,
        "`return` gives `{found}`, but the function is declared to return `{expected}`",
        label = "returned here",
        hint = "Return a value of type `{expected}`, or change the declared return type to `{found}`."
    );
    def_error!(
        return_value_in_void_function(found: &str) = E0001,
        "Cannot return a value of type {found} from a function declared `void`",
        hint = "A `void` function returns nothing: call the function on its own line, then write a bare `return;`."
    );
    def_error!(
        struct_literal_field_type_mismatch(
            type_name: &str,
            field: &str,
            expected: &str,
            found: &str,
        ) = E0001,
        "Field `{field}` of `{type_name}` holds `{expected}`, and this value is \
         `{found}`"
    );

    def_error!(
        assignment_type_mismatch(rhs: &str, lv_ty: &str) = E0001,
        "Cannot assign `{rhs}` to a place of type `{lv_ty}`",
        label = "assigned here",
        hint = "Assign a value of type `{lv_ty}`, or change the declared type of the place."
    );
    def_error!(
        ternary_branch_mismatch(then_ty: &str, else_ty: &str) = E0001,
        "The two branches of this ternary have different types: `{then_ty}` and `{else_ty}`",
        label = "branches disagree here",
        hint = "Make both branches produce the same type."
    );
    def_error!(
        ternary_cond_not_bool(found: &str) = E0001,
        "The condition of this ternary must be `bool`, but it is `{found}`",
        label = "not a `bool`",
        hint = "Compare the value explicitly, for example `x != 0`."
    );
    def_error!(
        range_bound_not_numeric_lo(found: &str) = E0001,
        "The lower bound of a range must be a number, but it is `{found}`",
        label = "not a number",
        hint = "Use an integer bound, for example `0..10`."
    );
    def_error!(
        range_bound_not_numeric_hi(found: &str) = E0001,
        "The upper bound of a range must be a number, but it is `{found}`",
        label = "not a number",
        hint = "Use an integer bound, for example `0..10`."
    );
    def_error!(
        range_bounds_type_mismatch(lo: &str, hi: &str) = E0001,
        "Range bounds have different types: lower is `{lo}`, upper is `{hi}`",
        label = "this bound differs from the lower one",
        hint = "Write both bounds with one numeric type, for example `0..n` with `n` an `i32`."
    );
    def_error!(
        match_arm_mismatch(first: &str, this: &str) = E0001,
        "This arm yields `{this}`, but the first arm yields `{first}`",
        label = "this arm's value",
        hint = "Give every arm a value of type `{first}`."
    );
    def_error!(
        array_count_not_integer(found: &str) = E0001,
        "The size of an array must be an integer, but it is `{found}`",
        label = "not an integer",
        hint = "Give the size as an integer literal, for example `new i32[8]`."
    );
    def_error!(
        array_index_not_integer(found: &str) = E0001,
        "An array index must be an integer, but it is `{found}`",
        label = "not an integer",
        hint = "Index with an integer value; convert a float index with `x as i32`."
    );
    def_error!(
        array_heterogeneous(expected: &str, found: &str) = E0001,
        "Array elements must share one type: the first is `{expected}`, this one is `{found}`",
        label = "a different type",
        hint = "Give every element the type `{expected}`, or split the values into separate arrays."
    );
    def_error!(
        spread_outside_array_literal() = E0735,
        "`...` spreads an array only inside `[ … ]`",
        hint = "Write `[...values]`, or drop the `...` to use the array itself."
    );
    def_error!(
        spread_operand_not_array(found: &str) = E0736,
        "Joining or spreading needs an array, but this value is `{found}`",
        hint = "Use a `T[]`, or put the value in one: `[value]`."
    );
    def_error!(
        array_copy_owned_element(elem: &str) = E0737,
        "Cannot copy `{elem}[]`: the copy and the original would both release the same \
         elements",
        hint = "Store `Shared<{elem}>` elements, so that both arrays hold them: the last \
                one releases them."
    );
    def_error!(
        future_all_operand_not_future_array(found: &str) = E0738,
        "`Future::all` takes a `Future<T>[]`, but this value is `{found}`",
        hint = "Pass an array of futures: `Future::all([spawn a(), spawn b()])`."
    );
    def_error!(
        future_all_arity(count: usize) = E0739,
        "`Future::all` takes one argument, the array of futures, but got {count}",
        hint = "Write `Future::all([a, b])`."
    );
    def_error!(
        argument_type_mismatch(expected: &str, found: &str) = E0001,
        "This argument is `{found}`, but the parameter expects `{expected}`",
        label = "passed here",
        hint = "Pass a value of type `{expected}`, or change the parameter's type."
    );
    def_error!(
        fixed_array_into_buffer_slot(expected: &str, found: &str) = E0001,
        "A `{found}` has a fixed size and cannot be used as a `{expected}`",
        hint = "Write `[...value]` to copy the elements into a new array."
    );
    def_error!(
        invalid_cast(from: &str, to: &str) = E0001,
        "Cannot cast `{from}` to `{to}`",
        label = "cast applied to this value",
        hint = "Cast between numbers, between pointers, or between classes related by inheritance."
    );

    def_error!(
        void_is_not_a_value() = E0001,
        "`void` is not the type of a value",
        label = "a value is expected here",
        hint = "`void` only says that a function returns nothing. Write the type of the \
                value, or remove this declaration."
    );

    def_error!(
        cast_void_operand(to: &str) = E0001,
        "This expression gives no value, so it cannot be cast to `{to}`",
        label = "produces no value",
        hint = "Give the function a return type, such as `: {to}`, and return a value."
    );

    def_error!(
        cast_void_call_operand(callee: &str, to: &str) = E0001,
        "`{callee}(...)` gives no value, so it cannot be cast to `{to}`",
        label = "returns `void`",
        hint = "Give it a return type, `fn {callee}(…) : {to}`, and return a value."
    );

    def_error!(
        implicit_float_to_int_forbidden(from: &str, to: &str) = E0001,
        "Cannot use `{from}` where `{to}` is expected: the fraction would be lost",
        hint = "Write the conversion: `x as {to}` drops the fraction, and gives the \
                nearest bound when the value is too large. `x.round()`, `x.floorToInt()` \
                and `x.ceilToInt()` round another way."
    );

    def_error!(
        string_concat_non_string(found: &str) = E0001,
        "A `{found}` cannot be joined to a `string`: it has no text form",
        label = "not a number, a `bool`, a `char` or a `string`",
        hint = "Give the type a `toString(self) : string` method and call it, or join one \
                of its fields."
    );

    def_error!(
        downcast_without_is_proof(from: &str, to: &str) = E0001,
        "`{from}` may not be a `{to}` here, so the cast needs a test first",
        hint = "Write `if (x is {to}) {{ … }}`: inside the block, `x` already is a \
                `{to}`, so the cast is safe and often not needed."
    );

    def_error!(
        cast_unrelated_classes(from: &str, to: &str) = E0001,
        "Cannot cast `{from}` to `{to}`: neither class extends the other",
        hint = "A cast goes from a class to one it extends, or back after an `is` test. \
                Give both classes a common base or trait, and use that type."
    );
    def_error!(
        refcount_non_shared(found: &str) = E0001,
        "This operation needs a `Shared<T>`, but the value is `{found}`",
        label = "not a `Shared` value",
        hint = "Make it shared first, with `share x` or `share new T(…)`."
    );

    // ── Generic-class instantiation (try_instantiate) ─────────────

    def_error!(
        non_generic_class_with_type_args(name: &str) = E0001,
        "Class `{name}` is not generic, so it takes no `<...>` type arguments",
        label = "type arguments given here",
        hint = "Remove the `<...>` list, for example `new {name}(...)`."
    );

    def_error!(
        generic_struct_forwarded_params(name: &str) = E0001,
        "Struct `{name}` cannot take the type parameter of another generic type",
        hint = "Write a concrete type, such as `{name}<i32>`, or declare `{name}` as a class."
    );

    /// E0001: a generic type written with the wrong number of type arguments.
    pub fn generic_arity_mismatch(name: &str, expected: usize, found: usize, span: Span) -> Self {
        let expected = counted(expected, "type argument");
        Self::new(
            ErrorCode::E0001,
            format!("`{name}` takes {expected}, but got {found}"),
            span,
        )
        .with_hint(format!("Write {expected} between `<` and `>`."))
    }

    def_error!(
        generic_arg_no_flat_abi(name: &str, position: usize) = E0001,
        "Type argument {position} of `{name}` is a type that a generic class cannot hold",
        hint = "Use a number, `bool`, `char`, `string`, a struct, an enum or a class. Put \
                an array or a tuple in a field of a class, and use that class."
    );

    def_error!(
        generic_arg_future_handle(name: &str, position: usize) = E0001,
        "Type argument {position} of `{name}` is a `Future<T>`, which a generic class \
         cannot hold",
        hint = "Keep the futures in an array, `Future<T>[]`. Join them all with `await \
                Future::all(fs)`, or one at a time with `await fs[i]`."
    );

    def_error!(
        generic_call_on_open_class_argument(name: &str) = E0001,
        "`{name}` cannot take a value whose type depends on the type parameter of the \
         class around this call",
        hint = "Call a method of the value instead, or give `{name}` a parameter of a \
                concrete type."
    );

    def_error!(
        generic_instantiation_too_deep(name: &str, max_depth: u32) = E0001,
        "`{name}` is nested in itself more than {max_depth} times: its type arguments \
         never stop growing",
        hint = "Put a class that is not generic between two uses of `{name}`, so that its \
                type arguments stop growing."
    );

    /// `T[count]` requires a non-negative integer literal count —
    /// emitted at sema rather than letting it through to a codegen
    /// loop that would never terminate.
    pub fn array_repeat_non_const(span: Span) -> Self {
        Self::new(
            ErrorCode::E0001,
            "Array repeat count must be a non-negative integer literal",
            span,
        )
    }

    def_error!(
        inline_array_place_needs_constant_fill(count: u64, elem: &str) = E0773,
        "A `{elem}[{count}]` can only be filled with a constant",
        hint = "The value is written {count} times, so a call here would run {count} \
                times. Write a literal, then set the elements in a loop: `for (i of \
                0..{count}) {{ values[i] = …; }}`."
    );
}

/// Secondary-label text builders for the type-mismatch family — keep
/// the user-facing fragment out of the call site so it stays a single
/// indexable home (mirrors `error::msg::internal::pre_pass_label`).
pub mod decl_label {
    /// "declared as `<ty>`" — the label rendered on the declared-type
    /// span of a `let x : T = init;` type mismatch.
    pub fn declared_as(ty_pretty: &str) -> String {
        format!("declared as {ty_pretty}")
    }
}
