//! Type-mismatch family — the bulk of E0001 diagnostics.

use axle_diagnostics::Span;
use axle_hir_core::ty::HirType;

use axle_hir::pretty;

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
            "class base must be a named type (traits or classes)",
            span,
        )
    }

    /// E0001 — a SIMD vector lane type is not a numeric primitive.
    /// Raised by `types::resolve_type` on the `Vec<elem, lanes>` form.
    pub fn simd_lane_not_numeric(span: Span) -> Self {
        Self::new(
            ErrorCode::E0001,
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
    def_error!(array_count_not_integer(found: &str) = E0001, "array count must be an integer, got {found}");
    def_error!(
        array_element_unsized() = E0001,
        "array element type has no storage representation",
        hint = "allocate an array of a sized type: a primitive \
                (i32/i64/f64/bool) or a class type."
    );
    def_error!(array_index_not_integer(found: &str) = E0001, "Array index must be an integer, got {found}");
    def_error!(
        array_heterogeneous(expected: &str, found: &str) = E0001,
        "Array elements must be homogeneous: expected {expected}, found {found}"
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
    def_error!(
        fixed_array_into_buffer_slot(expected: &str, found: &str) = E0001,
        "a `{found}` is laid out where it is declared and cannot fill a `{expected}`, \
         which holds a buffer of its own",
        hint = "Write `[...value]` to copy the elements into a new buffer."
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
        implicit_float_to_int_forbidden(from: &str, to: &str) = E0001,
        "cannot use `{from}` where `{to}` is expected: an implicit \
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
        generic_arg_future_handle(name: &str, position: usize) = E0001,
        "type argument #{position} of `{name}` is a `Future<T>` handle, which a \
         generic container cannot hold",
        hint = "Collect the handles in a `Future<T>[]` array: `await all fs` consumes \
                them together, `await fs[i]` one at a time."
    );

    def_error!(
        generic_call_on_open_class_argument(name: &str) = E0001,
        "generic function `{name}` cannot be called with a value whose type is a \
         generic class applied to the enclosing class's type parameter",
        hint = "call a method of that value instead, or give `{name}` a concrete \
                parameter type"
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
            ErrorCode::E0001,
            "Array repeat count must be a non-negative integer literal",
            span,
        )
    }

    def_error!(
        inline_array_place_needs_constant_fill(count: u64, elem: &str) = E0773,
        "an inline `{elem}[{count}]` place can only be initialised from a constant, \
         and this fill is not one",
        hint = "The place holds its {count} elements itself, so the initialiser \
                becomes {count} copies of the fill — a fill that reads or calls \
                would run that many times. Store the fill in a local and write \
                the elements with an index loop instead."
    );

    /// `narrowChecked` written with anything but one type argument and one value.
    pub fn checked_narrow_shape(span: Span) -> Self {
        Self::with_hint(
            ErrorCode::E0001,
            "`narrowChecked` takes one target type and one value: `narrowChecked<i8>(x)`"
                .to_string(),
            span,
            "The target type is what the check is against, so it is written \
             rather than inferred.",
        )
    }

    /// `narrowChecked<T>(x)` where either side is not an integer. The check is a
    /// comparison against `T`'s range, which only an integer has.
    pub fn checked_narrow_not_integer(from: &str, to: &str, span: Span) -> Self {
        Self::with_hint(
            ErrorCode::E0001,
            format!("`narrowChecked` converts between integers, not `{from}` to `{to}`"),
            span,
            "Use `as` for a float or a pointer conversion; a checked narrowing \
             compares against the target's integer range.",
        )
    }

    /// `narrowChecked<T>(x)` where `T` holds every value of `x`'s type. The trap
    /// could not fire, so the reader's belief that one is checked is wrong.
    pub fn checked_narrow_is_lossless(from: &str, to: &str, span: Span) -> Self {
        Self::with_hint(
            ErrorCode::E0001,
            format!("`narrowChecked<{to}>` checks nothing here: `{to}` holds every `{from}`"),
            span,
            "Drop the `narrowChecked` — the conversion is lossless — or narrow to a \
             type that cannot hold every value of the source.",
        )
    }

    /// `narrowChecked<T>(x)` whose operand sema proved is never a `T`: the trap
    /// fires on every execution, so the program cannot run.
    pub fn checked_narrow_always_traps(
        proven: &str,
        ty: &HirType,
        range: (i128, i128),
        span: Span,
    ) -> Self {
        let ty_name = pretty::pretty_type(&[], ty);
        Self::with_hint(
            ErrorCode::E0001,
            format!(
                "`narrowChecked<{}>` always traps here: the operand is {}, and `{}` \
                 holds {}..={}",
                ty_name, proven, ty_name, range.0, range.1
            ),
            span,
            "The check would fail on every execution — the belief this asserts \
             is wrong, not merely unproven.",
        )
    }

    /// A narrowing `as` whose operand sema proved no reading of the target's
    /// width can represent — the cast loses information on every execution,
    /// not merely on some.
    ///
    /// The window is the target's **width**, not its signedness: `0xFF as i8`
    /// names the byte `0xFF` and is the ordinary way to write one, so an
    /// operand that fits the width read either way is a bit pattern and is
    /// accepted. `300 as i8` is no byte at all, and is the same defect as
    /// `let y : i8 = 300`, which is rejected one line higher.
    ///
    /// Only a *provable* miss is reported. An operand whose range sema cannot
    /// bound, or one that fits on some path, truncates as `as` says it does —
    /// refusing those would reject the bounded counters and the masks that
    /// make a narrowing correct.
    pub fn narrowing_cast_out_of_range(
        proven: &str,
        ty: &HirType,
        bits: u32,
        window: (i128, i128),
        span: Span,
    ) -> Self {
        let ty_name = pretty::pretty_type(&[], ty);
        Self::with_hint(
            ErrorCode::E0001,
            format!(
                "Cast to `{}` cannot represent the operand: it is {}, and no \
                 {}-bit value is in that range (`{}..={}`, read signed or \
                 unsigned)",
                ty_name, proven, bits, window.0, window.1
            ),
            span,
            "Widen the target type, or mask the operand first (`(x & 0xff) as i8`) \
             when a truncation is what you mean.",
        )
    }

    /// `a == b` on an aggregate operand — a `struct`, a tuple, a fixed-size
    /// array, a SIMD vector, a function value, or a `T | null` over one against anything but
    /// `null`. There is no structural comparison to lower it to, and no
    /// derivation could supply one: which fields are part of a value's
    /// identity is a decision its author makes.
    pub fn equality_on_aggregate(ty: &str, span: Span) -> Self {
        Self::with_hint(
            ErrorCode::E0761,
            format!("`{ty}` has no equality: `==` compares content, and only numbers, strings, payload-free enums and types with an `equals` have one"),
            span,
            "Add `@derive(Eq)` to the type to compare it field by field, or write \
             `equals`. To ask whether two names hold the same object, use `===`. \
             A `T | null` may still be compared against `null`.",
        )
    }

    /// Integer literal value doesn't fit the declared sized integer type
    /// (e.g. `let x : i8 = 1000;`). Sema rejects so the user sees a span'd
    /// diagnostic instead of a silent codegen-time truncation.
    pub fn int_literal_out_of_range(
        value: i128,
        ty: &HirType,
        range: (i128, i128),
        span: Span,
    ) -> Self {
        // Rendered by `pretty_type`, the one place a type is spelled for a user.
        // An enumeration here would be a second list that falls behind: this site
        // answered `<sized int>` for every type it had not been taught, naming
        // neither the type the user wrote nor why the range is what it is.
        let ty_name = pretty::pretty_type(&[], ty);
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
}

/// How a proven operand range reads in a diagnostic: `` `7` `` for a
/// singleton, ``in `0..=9` `` for a window.
///
/// Both narrowing refusals — [`SemanticError::narrowing_cast_out_of_range`]
/// and [`SemanticError::checked_narrow_always_traps`] — say the same thing
/// about the same fact, so they say it in the same words from one place. Two
/// `format!`s of one sentence at two diagnostic sites is the duplication
/// CONV-008 names, and it drifts on the first reword.
pub fn proven_range(lo: i128, hi: i128) -> String {
    match lo == hi {
        true => format!("`{lo}`"),
        false => format!("in `{lo}..={hi}`"),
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
