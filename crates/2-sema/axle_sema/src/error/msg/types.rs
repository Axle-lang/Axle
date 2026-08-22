//! Type-mismatch family — the bulk of E0001 diagnostics.

use crate::error::diag::def_error;
use crate::error::SemanticError;
use axle_ast::Span;
use axle_hir::HirType;

impl SemanticError {
    /// Generic "expected X, got Y" used by callers that compose
    /// their own message; prefer one of the named factories below
    /// when it fits.
    pub fn type_mismatch(message: impl Into<String>, span: Span) -> Self {
        Self::new(crate::error::ErrorCode::E0001, message, span)
    }

    /// E0001 — class base reference is not a named type (trait /
    /// class). Raised by `type_def::class::resolve_inherited_type`.
    pub fn class_base_not_named(span: Span) -> Self {
        Self::new(
            crate::error::ErrorCode::E0001,
            "class base must be a named type (traits or classes)",
            span,
        )
    }

    /// E0001 — a SIMD vector lane type is not a numeric primitive.
    /// Raised by `types::resolve_type` on the `Vec<elem, lanes>` form.
    pub fn simd_lane_not_numeric(span: Span) -> Self {
        Self::new(
            crate::error::ErrorCode::E0001,
            "SIMD vector lane must be a numeric primitive (i8..i64 / f32 / f64)",
            span,
        )
    }

    def_error!(undefined_type(type_name: &str) = E0014, "Undefined type: {type_name}");
    def_error!(deref_non_pointer(found: &str) = E0001, "Cannot dereference non-pointer type {found}");
    def_error!(
        var_decl_type_mismatch(declared: &str, initializer: &str) = E0001,
        "Type mismatch: declared {declared}, initializer is {initializer}"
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
        "Return type mismatch: expected {expected}, found {found}"
    );
    def_error!(
        struct_literal_field_type_mismatch(
            type_name: &str,
            field: &str,
            expected: &str,
            found: &str,
        ) = E0001,
        "field `{field}` of `{type_name}` holds `{expected}`, and this value is \
         `{found}`"
    );

    def_error!(
        assignment_type_mismatch(rhs: &str, lv_ty: &str) = E0001,
        "Cannot assign {rhs} to a slot of type {lv_ty}"
    );
    def_error!(
        ternary_branch_mismatch(then_ty: &str, else_ty: &str) = E0001,
        "Ternary branches have incompatible types: {then_ty} vs {else_ty}"
    );
    def_error!(
        ternary_cond_not_bool(found: &str) = E0001,
        "Ternary condition must be bool, got {found}"
    );
    def_error!(
        range_bound_not_numeric_lo(found: &str) = E0001,
        "Range bound must be numeric, got {found} on the lower side"
    );
    def_error!(
        range_bound_not_numeric_hi(found: &str) = E0001,
        "Range bound must be numeric, got {found} on the upper side"
    );
    def_error!(
        range_bounds_type_mismatch(lo: &str, hi: &str) = E0001,
        "Range bounds must share a numeric type: lower is {lo}, upper is {hi}"
    );
    def_error!(
        match_arm_mismatch(first: &str, this: &str) = E0001,
        "Match arms must share a type: first is {first}, this arm is {this}"
    );
    def_error!(malloc_count_not_integer(found: &str) = E0001, "malloc count must be an integer, got {found}");
    def_error!(
        malloc_unsized_element() = E0001,
        "malloc element type has no storage representation",
        hint = "allocate an array of a sized type: a primitive \
                (i32/i64/f64/bool) or a class type."
    );
    def_error!(array_index_not_integer(found: &str) = E0001, "Array index must be an integer, got {found}");
    def_error!(
        array_heterogeneous(first: &str, found: &str) = E0001,
        "Array elements must be homogeneous: first is {first}, found {found}"
    );
    def_error!(
        spread_outside_array_literal() = E0735,
        "a `...` spread is only allowed inside an array literal `[ … ]`",
        hint = "wrap the spread in an array literal, e.g. `[ ...arr ]`, or \
                drop the `...` to use the value directly."
    );
    def_error!(
        spread_operand_not_array(found: &str) = E0736,
        "a spread / `+` / `.concat` needs an array; `{found}` is not `T[]`",
        hint = "spread and array concatenation apply only to arrays. \
                Check the operand's type."
    );
    def_error!(
        array_copy_owned_element(elem: &str) = E0737,
        "cannot copy `{elem}[]`: its elements own a resource, so a copy \
         would create two owners and double-free at scope exit",
        hint = "wrap the elements in `Shared<…>` so a copy co-owns the \
                referent (refcounted) instead of duplicating ownership."
    );
    def_error!(
        async_all_operand_not_future_array(found: &str) = E0738,
        "`Async::all` / `await all` needs a `Future<T>[]`; `{found}` is not an array of futures",
        hint = "pass an array literal or variable whose element type is `Future<T>`."
    );
    def_error!(
        async_all_arity(count: usize) = E0739,
        "`Async::all` takes exactly one argument (the futures array), found {count}",
        hint = "call it as `Async::all(futures)`."
    );
    def_error!(
        argument_type_mismatch(expected: &str, found: &str) = E0001,
        "Argument type mismatch: expected {expected}, found {found}"
    );
    def_error!(invalid_cast(from: &str, to: &str) = E0001, "invalid cast: cannot cast {from} to {to}");

    def_error!(
        cast_void_operand(to: &str) = E0001,
        "the operand of this cast has type `void` — it produces no value to cast to `{to}`",
        hint = "this is usually a call to a function with no return type; \
                give that function a `: T` return annotation so it returns a value"
    );

    def_error!(
        cast_void_call_operand(callee: &str, to: &str) = E0001,
        "`{callee}(...)` returns `void` — there is no value to cast to `{to}`",
        hint = "`{callee}` is declared with no return type (it defaults to \
                `void`); add one, e.g. `fn {callee}(...) : {to}`"
    );

    def_error!(
        float_to_int_cast_forbidden(from: &str, to: &str) = E0001,
        "cannot cast `{from}` to `{to}` with `as`: a float-to-int conversion \
         is lossy and its rounding / out-of-range behaviour must be explicit",
        hint = "Use an explicit conversion: `Math::round(x)` (nearest), \
                `Math::truncToInt(x)` (toward zero), `Math::floorToInt(x)`, \
                or `Math::ceilToInt(x)`."
    );

    def_error!(
        implicit_float_to_int_forbidden(from: &str, to: &str) = E0001,
        "cannot pass `{from}` where `{to}` is expected: an implicit \
         float-to-int conversion is lossy and its rounding / out-of-range \
         behaviour must be named, just as the surface `as` cast requires",
        hint = "Use an explicit conversion at the call / return site: \
                `Math::round(x)` (nearest), `Math::truncToInt(x)` (toward \
                zero), `Math::floorToInt(x)`, or `Math::ceilToInt(x)`."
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
        "downcast `{from} as {to}` is only allowed where an `is` test has \
         already proven the type",
        hint = "Guard the cast with an `is` test: `if (x is T) {{ … }}`. Inside \
                that block the value is seen as the subclass, so the downcast \
                is a checked, zero-cost narrowing."
    );

    def_error!(
        cast_unrelated_classes(from: &str, to: &str) = E0001,
        "cast `{from} as {to}` is impossible — the two classes are not related \
         by inheritance, so the conversion can never succeed at runtime",
        hint = "Check the class hierarchy: only upcasts (subclass to ancestor) \
                are permitted. If you actually need a sibling reinterpret, route \
                through a common base class."
    );
    def_error!(refcount_non_shared(found: &str) = E0001,
        "Refcount operations require a `shared<T>` (HeapShared) operand, got {found}");

    // ── Generic-class instantiation (try_instantiate) ─────────────

    def_error!(
        non_generic_class_with_type_args(name: &str) = E0001,
        "class `{name}` is not generic; remove the `<...>` type arguments",
        hint = "remove the type-argument list"
    );

    def_error!(
        generic_struct_forwarded_params(name: &str) = E0001,
        "struct `{name}` cannot be instantiated with another generic's type \
         parameters — a value type needs its concrete layout here",
        hint = "instantiate it with concrete types, or hold it behind a class"
    );

    def_error!(
        generic_arity_mismatch(name: &str, expected: usize, found: usize) = E0001,
        "class `{name}` expects {expected} type argument(s), got {found}",
        hint = "supply {expected} type argument(s) inside `<...>`"
    );

    def_error!(
        generic_arg_no_flat_abi(name: &str, position: usize) = E0001,
        "type argument #{position} of `{name}` has no flat ABI representation",
        hint = "use a primitive (i32/i64/f64/string) or a class type"
    );

    def_error!(
        generic_instantiation_too_deep(name: &str, max_depth: u32) = E0001,
        "generic instantiation of `{name}` exceeds the maximum nesting \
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
            crate::error::ErrorCode::E0001,
            "Array repeat count must be a non-negative integer literal",
            span,
        )
    }

    /// Integer literal value doesn't fit the declared sized
    /// integer type (e.g. `let x : i8 = 1000;`). Sema rejects so
    /// the user sees a span'd diagnostic instead of a silent
    /// codegen-time truncation.
    pub fn int_literal_out_of_range(
        value: i128,
        ty: &HirType,
        range: (i128, i128),
        span: Span,
    ) -> Self {
        // Rendered by `pretty_type`, the one place a type is spelled for a
        // user (CONV-009). An enumeration here would be a second list, and a
        // second list is one that can fall behind: this site answered
        // `<sized int>` for every type it had not been taught, which names
        // neither the type the user wrote nor why the range is what it is.
        // No type table is needed — a primitive int consults none.
        let ty_name = crate::pretty::pretty_type(&[], ty);
        Self::with_hint(
            crate::error::ErrorCode::E0001,
            format!(
                "Integer literal `{}` is out of range for `{}` (valid: {}..={})",
                value, ty_name, range.0, range.1
            ),
            span,
            "Use a wider integer type or pick a value within range.",
        )
    }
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
