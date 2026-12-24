//! Type-mismatch family — the bulk of E0001 diagnostics.

use axle_diagnostics::Span;

use crate::error::diag::def_error;
use crate::error::{ErrorCode, SemanticError};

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
        "`{ty} | null` has no representation: `{ty}` is a value type that owns a \
         resource, and its release would have to be gated on the present flag",
        hint = "A value type holding a `string`, an object, a `Shared` / `Weak` \
                handle or an array cannot be made nullable yet. Make it a class \
                — a class reference is nullable through the null pointer."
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
        array_element_unsized() = E0001,
        "Array element type has no storage representation",
        hint = "allocate an array of a sized type: a primitive \
                (i32/i64/f64/bool) or a class type."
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
        "A `...` spread is only allowed inside an array literal `[ … ]`",
        hint = "wrap the spread in an array literal, e.g. `[ ...arr ]`, or \
                drop the `...` to use the value directly."
    );
    def_error!(
        spread_operand_not_array(found: &str) = E0736,
        "A spread / `+` / `.concat` needs an array; `{found}` is not `T[]`",
        hint = "spread and array concatenation apply only to arrays. \
                Check the operand's type."
    );
    def_error!(
        array_copy_owned_element(elem: &str) = E0737,
        "Cannot copy `{elem}[]`: its elements own a resource, so a copy \
         would create two owners and double-free at scope exit",
        hint = "wrap the elements in `Shared<…>` so a copy co-owns the \
                referent (refcounted) instead of duplicating ownership."
    );
    def_error!(
        future_all_operand_not_future_array(found: &str) = E0738,
        "`Future::all` needs a `Future<T>[]`; `{found}` is not an array of futures",
        hint = "pass an array literal or variable whose element type is `Future<T>`."
    );
    def_error!(
        future_all_arity(count: usize) = E0739,
        "`Future::all` takes exactly one argument (the futures array), found {count}",
        hint = "call it as `Future::all(futures)`."
    );
    def_error!(
        argument_type_mismatch(expected: &str, found: &str) = E0001,
        "This argument is `{found}`, but the parameter expects `{expected}`",
        label = "passed here",
        hint = "Pass a value of type `{expected}`, or change the parameter's type."
    );
    def_error!(
        fixed_array_into_buffer_slot(expected: &str, found: &str) = E0001,
        "A `{found}` is laid out where it is declared and cannot fill a `{expected}`, \
         which holds a buffer of its own",
        hint = "Write `[...value]` to copy the elements into a new buffer."
    );
    def_error!(
        invalid_cast(from: &str, to: &str) = E0001,
        "Cannot cast `{from}` to `{to}`",
        label = "cast applied to this value",
        hint = "Cast between numbers, between pointers, or between classes related by inheritance."
    );

    def_error!(
        cast_void_operand(to: &str) = E0001,
        "The operand of this cast has type `void`, so there is no value to cast to `{to}`",
        label = "produces no value",
        hint = "This is usually a call to a function with no return type. Give that \
                function a `: T` return annotation so it returns a value."
    );

    def_error!(
        cast_void_call_operand(callee: &str, to: &str) = E0001,
        "`{callee}(...)` returns `void`, so there is no value to cast to `{to}`",
        label = "returns `void`",
        hint = "`{callee}` is declared with no return type, which defaults to \
                `void`. Add one, for example `fn {callee}(...) : {to}`."
    );

    def_error!(
        implicit_float_to_int_forbidden(from: &str, to: &str) = E0001,
        "Cannot use `{from}` where `{to}` is expected: an implicit \
         float-to-int conversion is lossy, and the rounding it would take \
         has to be named at the site",
        hint = "Write the conversion: `x as {to}` truncates toward zero and \
                saturates out of range, or name another rounding with \
                `x.round()` (nearest), `x.floorToInt()`, `x.ceilToInt()`."
    );

    def_error!(
        string_concat_non_string(found: &str) = E0001,
        "Cannot concatenate {found} with a string — no implicit \
         conversion to `string` is available for this type",
        hint = "Wrap the operand with one of the `std/text` stringify \
                helpers: `i32ToString(...)`, `i64ToString(...)`, \
                `f64ToString(...)`, `boolToString(...)`."
    );

    def_error!(
        downcast_without_is_proof(from: &str, to: &str) = E0001,
        "Downcast `{from} as {to}` is only allowed where an `is` test has \
         already proven the type",
        hint = "Guard the cast with an `is` test: `if (x is T) {{ … }}`. Inside \
                that block the value is seen as the subclass, so the downcast \
                is a checked, zero-cost narrowing."
    );

    def_error!(
        cast_unrelated_classes(from: &str, to: &str) = E0001,
        "Cast `{from} as {to}` is impossible — the two classes are not related \
         by inheritance, so the conversion can never succeed at runtime",
        hint = "Check the class hierarchy: only upcasts (subclass to ancestor) \
                are permitted. If you actually need a sibling reinterpret, route \
                through a common base class."
    );
    def_error!(
        refcount_non_shared(found: &str) = E0001,
        "This operation needs a `Shared<T>` value, but the operand is `{found}`",
        label = "not a `Shared` value",
        hint = "Share the value first with `share`, or pass a `Shared<T>` handle."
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
        "Struct `{name}` cannot be instantiated with another generic's type \
         parameters — a value type needs its concrete layout here",
        hint = "instantiate it with concrete types, or hold it behind a class"
    );

    def_error!(
        generic_arity_mismatch(name: &str, expected: usize, found: usize) = E0001,
        "Class `{name}` expects {expected} type argument(s), got {found}",
        hint = "supply {expected} type argument(s) inside `<...>`"
    );

    def_error!(
        generic_arg_no_flat_abi(name: &str, position: usize) = E0001,
        "Type argument #{position} of `{name}` has no flat ABI representation",
        hint = "use a primitive (i32/i64/f64/string) or a class type"
    );

    def_error!(
        generic_arg_future_handle(name: &str, position: usize) = E0001,
        "Type argument #{position} of `{name}` is a `Future<T>` handle, which a \
         generic container cannot hold",
        hint = "Collect the handles in a `Future<T>[]` array: `await Future::all(fs)` consumes \
                them together, `await fs[i]` one at a time."
    );

    def_error!(
        generic_call_on_open_class_argument(name: &str) = E0001,
        "Generic function `{name}` cannot be called with a value whose type is a \
         generic class applied to the enclosing class's type parameter",
        hint = "call a method of that value instead, or give `{name}` a concrete \
                parameter type"
    );

    def_error!(
        generic_instantiation_too_deep(name: &str, max_depth: u32) = E0001,
        "Generic instantiation of `{name}` exceeds the maximum nesting \
         depth ({max_depth} levels) — likely a self-referential generic",
        hint = "break the recursion by introducing a non-generic wrapper \
                class or using a boxed indirection \
                (`shared<T>`/`HeapOwned<T>`) on the recursive field."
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
        "An inline `{elem}[{count}]` place can only be initialised from a constant, \
         and this fill is not one",
        hint = "The place holds its {count} elements itself, so the initializer \
                becomes {count} copies of the fill — a fill that reads or calls \
                would run that many times. Store the fill in a local and write \
                the elements with an index loop instead."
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
