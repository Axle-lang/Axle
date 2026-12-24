//! Canonical primitive-receiver method surface — the **single source of
//! truth** shared by sema's primitive method dispatcher
//! (`axle_sema_lowering::hir_builder::…::primitives`) and the LSP's member
//! completion (`axle_lsp::completion::members`).
//!
//! `string` / numeric primitives carry no `HirTypeDef` method table; a
//! `receiver.method(args)` call is lowered to the stdlib free function
//! named here, with the receiver passed as its first argument. Both the
//! dispatcher (which resolves a call) and the LSP (which enumerates the
//! surface for completion) read these tables, so the two can never drift.
//! The RHS symbols live in [`axle_common::abi::stdlib_text`], shared with
//! the `extern "C" fn __stringX` declarations in `axle_stdlib/axle/text/text.axle`.

use axle_common::abi::{stdlib_math as math_sym, stdlib_text as sym};

use crate::ty::HirType;

/// One primitive method: its name, the stdlib free-function symbol it
/// lowers to, and its return type.
pub struct PrimitiveMethod {
    pub name: &'static str,
    pub symbol: &'static str,
    pub ret: HirType,
}

/// The `string` primitive method surface.
pub const STRING_METHODS: &[PrimitiveMethod] = &[
    m("isEmpty", sym::STRING_IS_EMPTY, HirType::Bool),
    m("isBlank", sym::STRING_IS_BLANK, HirType::Bool),
    m("substring", sym::STRING_SUBSTRING, HirType::String),
    m("substringFrom", sym::STRING_SUBSTRING_FROM, HirType::String),
    m("trim", sym::STRING_TRIM, HirType::String),
    m("trimStart", sym::STRING_TRIM_START, HirType::String),
    m("trimEnd", sym::STRING_TRIM_END, HirType::String),
    m("toLowerCase", sym::STRING_TO_LOWER_CASE, HirType::String),
    m("toUpperCase", sym::STRING_TO_UPPER_CASE, HirType::String),
    m("startsWith", sym::STRING_STARTS_WITH, HirType::Bool),
    m("endsWith", sym::STRING_ENDS_WITH, HirType::Bool),
    m("contains", sym::STRING_CONTAINS, HirType::Bool),
    m("indexOf", sym::STRING_INDEX_OF, HirType::I32),
    m("lastIndexOf", sym::STRING_LAST_INDEX_OF, HirType::I32),
    m("replace", sym::STRING_REPLACE, HirType::String),
    m("repeat", sym::STRING_REPEAT, HirType::String),
    m("concat", sym::STRING_CONCAT, HirType::String),
    m("reverse", sym::STRING_REVERSE, HirType::String),
    m("equals", sym::STRING_EQUALS, HirType::Bool),
    m(
        "equalsIgnoreCase",
        sym::STRING_EQUALS_IGNORE_CASE,
        HirType::Bool,
    ),
    m("compareTo", sym::STRING_COMPARE, HirType::I32),
    // `charAt` and `charCodeAt` share one FFI symbol — both walk
    // codepoints; `charCodeAt` is the conventional alias.
    m("charAt", sym::STRING_CHAR_AT, HirType::I32),
    m("charCodeAt", sym::STRING_CHAR_AT, HirType::I32),
    m("byteAt", sym::STRING_BYTE_AT, HirType::I32),
    m("padStart", sym::STRING_PAD_START, HirType::String),
    m("padEnd", sym::STRING_PAD_END, HirType::String),
    m("hashCode", sym::STRING_HASH_CODE, HirType::I32),
    // Text → value. The subject of a parse is the text, so it reads off the
    // string rather than the type produced. Each throws `ParseException`, which
    // the resolved stdlib function declares and the call inherits — the enclosing
    // function needs `! ParseException` or a `try`, as for a written-out
    // `parseI32(s)`.
    m("toI32", math_sym::STRING_TO_I32, HirType::I32),
    m("toI64", math_sym::STRING_TO_I64, HirType::I64),
    m("toF64", math_sym::STRING_TO_F64, HirType::F64),
    m("toBool", math_sym::STRING_TO_BOOL, HirType::Bool),
];

/// One numeric / bool primitive method, keyed by receiver type.
pub struct NumericMethod {
    pub receiver: HirType,
    pub name: &'static str,
    pub symbol: &'static str,
    pub ret: HirType,
}

/// The numeric / bool primitive method surface (`x.sqrt()`, `n.abs()`,
/// `a.min(b)`, `n.toString()`).
///
/// Keyed on **exact** receiver equality, so `min` on `i32` and on `i64` are
/// two rows: the resolved stdlib function's own signature is what
/// `check_call_signature` widens the argument against, and one row cannot
/// stand for two signatures. [`admits_receiver`] admits every integer by its
/// kind and every other numeric receiver by the rows of this table, so naming a
/// non-integer receiver here is what offers it to the primitive path — there is
/// no second gate to update. The row's `symbol` must still name a
/// top-level function the stdlib actually declares, and a row's `ret` must be
/// the type that function returns; the tests below check the return type,
/// and the CLI integration test `primitive_method_table` checks the symbol
/// resolves in the shipped metadata.
pub const NUMERIC_METHODS: &[NumericMethod] = &[
    // f64 — roots and powers.
    n(HirType::F64, "sqrt", math_sym::F64_SQRT, HirType::F64),
    n(HirType::F64, "pow", math_sym::F64_POW, HirType::F64),
    // f64 — rounding. `round` narrows; the other three stay in the domain.
    n(HirType::F64, "floor", math_sym::F64_FLOOR, HirType::F64),
    n(HirType::F64, "ceil", math_sym::F64_CEIL, HirType::F64),
    n(HirType::F64, "trunc", math_sym::F64_TRUNC, HirType::F64),
    n(HirType::F64, "round", math_sym::F64_ROUND, HirType::I64),
    // f64 — magnitude and ordering.
    n(HirType::F64, "abs", math_sym::F64_ABS, HirType::F64),
    n(HirType::F64, "min", math_sym::F64_MIN, HirType::F64),
    n(HirType::F64, "max", math_sym::F64_MAX, HirType::F64),
    // f64 — classification.
    n(HirType::F64, "isNaN", math_sym::F64_IS_NAN, HirType::Bool),
    n(
        HirType::F64,
        "isFinite",
        math_sym::F64_IS_FINITE,
        HirType::Bool,
    ),
    n(
        HirType::F64,
        "isInfinite",
        math_sym::F64_IS_INFINITE,
        HirType::Bool,
    ),
    // i32 / i64 — magnitude and ordering.
    n(HirType::I32, "abs", math_sym::I32_ABS, HirType::I32),
    n(HirType::I32, "min", math_sym::I32_MIN_OF, HirType::I32),
    n(HirType::I32, "max", math_sym::I32_MAX_OF, HirType::I32),
    n(HirType::I64, "abs", math_sym::I64_ABS, HirType::I64),
    n(HirType::I64, "min", math_sym::I64_MIN_OF, HirType::I64),
    n(HirType::I64, "max", math_sym::I64_MAX_OF, HirType::I64),
    // i32 / i64 — checked magnitude: throws `ArithmeticException` on the
    // type's minimum instead of wrapping, unlike the plain `abs` above.
    n(
        HirType::I32,
        "absChecked",
        math_sym::I32_ABS_CHECKED,
        HirType::I32,
    ),
    n(
        HirType::I64,
        "absChecked",
        math_sym::I64_ABS_CHECKED,
        HirType::I64,
    ),
    // f64 — cube root and the remaining transcendentals.
    n(HirType::F64, "cbrt", math_sym::F64_CBRT, HirType::F64),
    n(HirType::F64, "exp", math_sym::F64_EXP, HirType::F64),
    n(HirType::F64, "ln", math_sym::F64_LN, HirType::F64),
    n(HirType::F64, "log2", math_sym::F64_LOG2, HirType::F64),
    n(HirType::F64, "log10", math_sym::F64_LOG10, HirType::F64),
    // f64 — trigonometric.
    n(HirType::F64, "sin", math_sym::F64_SIN, HirType::F64),
    n(HirType::F64, "cos", math_sym::F64_COS, HirType::F64),
    n(HirType::F64, "tan", math_sym::F64_TAN, HirType::F64),
    n(HirType::F64, "asin", math_sym::F64_ASIN, HirType::F64),
    n(HirType::F64, "acos", math_sym::F64_ACOS, HirType::F64),
    n(HirType::F64, "atan", math_sym::F64_ATAN, HirType::F64),
    // f64 — hyperbolic.
    n(HirType::F64, "sinh", math_sym::F64_SINH, HirType::F64),
    n(HirType::F64, "cosh", math_sym::F64_COSH, HirType::F64),
    n(HirType::F64, "tanh", math_sym::F64_TANH, HirType::F64),
    // f64 — sign and the sanctioned float→int conversions.
    n(HirType::F64, "sign", math_sym::F64_SIGN, HirType::F64),
    n(
        HirType::F64,
        "truncToInt",
        math_sym::F64_TRUNC_TO_INT,
        HirType::I64,
    ),
    n(
        HirType::F64,
        "floorToInt",
        math_sym::F64_FLOOR_TO_INT,
        HirType::I64,
    ),
    n(
        HirType::F64,
        "ceilToInt",
        math_sym::F64_CEIL_TO_INT,
        HirType::I64,
    ),
    // Rendering.
    n(
        HirType::I32,
        "toString",
        sym::I32_TO_STRING,
        HirType::String,
    ),
    n(
        HirType::I64,
        "toString",
        sym::I64_TO_STRING,
        HirType::String,
    ),
    n(
        HirType::F64,
        "toString",
        sym::F64_TO_STRING,
        HirType::String,
    ),
    n(
        HirType::Bool,
        "toString",
        sym::BOOL_TO_STRING,
        HirType::String,
    ),
    // i32 / i64 — radix rendering, unsigned interpretation.
    n(HirType::I32, "toHex", math_sym::I32_TO_HEX, HirType::String),
    n(HirType::I32, "toBin", math_sym::I32_TO_BIN, HirType::String),
    n(HirType::I32, "toOct", math_sym::I32_TO_OCT, HirType::String),
    n(HirType::I64, "toHex", math_sym::I64_TO_HEX, HirType::String),
    n(HirType::I64, "toBin", math_sym::I64_TO_BIN, HirType::String),
    // f32 — the whole f64 surface, at the narrower width. `f32` is a
    // neighbour of `f64` and must not be missing an operation it has: every
    // f64 row above is mirrored here, the predicates reading the 32-bit
    // encoding (`__f32IsNaN` in `std/numeric/ieee`) and the rest delegating
    // to their `f64` twins through the exact widening cast.
    n(HirType::F32, "sqrt", math_sym::F32_SQRT, HirType::F32),
    n(HirType::F32, "pow", math_sym::F32_POW, HirType::F32),
    n(HirType::F32, "floor", math_sym::F32_FLOOR, HirType::F32),
    n(HirType::F32, "ceil", math_sym::F32_CEIL, HirType::F32),
    n(HirType::F32, "trunc", math_sym::F32_TRUNC, HirType::F32),
    n(HirType::F32, "round", math_sym::F32_ROUND, HirType::I64),
    n(HirType::F32, "abs", math_sym::F32_ABS, HirType::F32),
    n(HirType::F32, "min", math_sym::F32_MIN, HirType::F32),
    n(HirType::F32, "max", math_sym::F32_MAX, HirType::F32),
    n(HirType::F32, "isNaN", math_sym::F32_IS_NAN, HirType::Bool),
    n(
        HirType::F32,
        "isFinite",
        math_sym::F32_IS_FINITE,
        HirType::Bool,
    ),
    n(
        HirType::F32,
        "isInfinite",
        math_sym::F32_IS_INFINITE,
        HirType::Bool,
    ),
    n(HirType::F32, "cbrt", math_sym::F32_CBRT, HirType::F32),
    n(HirType::F32, "exp", math_sym::F32_EXP, HirType::F32),
    n(HirType::F32, "ln", math_sym::F32_LN, HirType::F32),
    n(HirType::F32, "log2", math_sym::F32_LOG2, HirType::F32),
    n(HirType::F32, "log10", math_sym::F32_LOG10, HirType::F32),
    n(HirType::F32, "sin", math_sym::F32_SIN, HirType::F32),
    n(HirType::F32, "cos", math_sym::F32_COS, HirType::F32),
    n(HirType::F32, "tan", math_sym::F32_TAN, HirType::F32),
    n(HirType::F32, "asin", math_sym::F32_ASIN, HirType::F32),
    n(HirType::F32, "acos", math_sym::F32_ACOS, HirType::F32),
    n(HirType::F32, "atan", math_sym::F32_ATAN, HirType::F32),
    n(HirType::F32, "sinh", math_sym::F32_SINH, HirType::F32),
    n(HirType::F32, "cosh", math_sym::F32_COSH, HirType::F32),
    n(HirType::F32, "tanh", math_sym::F32_TANH, HirType::F32),
    n(HirType::F32, "sign", math_sym::F32_SIGN, HirType::F32),
    n(
        HirType::F32,
        "truncToInt",
        math_sym::F32_TRUNC_TO_INT,
        HirType::I64,
    ),
    n(
        HirType::F32,
        "floorToInt",
        math_sym::F32_FLOOR_TO_INT,
        HirType::I64,
    ),
    n(
        HirType::F32,
        "ceilToInt",
        math_sym::F32_CEIL_TO_INT,
        HirType::I64,
    ),
    n(
        HirType::F32,
        "toString",
        sym::F32_TO_STRING,
        HirType::String,
    ),
    // u8 / u16 / u32 / u64 — the operations an unsigned value has. `abs` and
    // `absChecked` are deliberately absent: a value with no sign has no
    // magnitude to strip, and a row that returned its argument unchanged
    // would be a method that lies. `min` / `max` compare with the unsigned
    // ordering the receiver's type selects.
    n(HirType::U8, "min", math_sym::U8_MIN_OF, HirType::U8),
    n(HirType::U8, "max", math_sym::U8_MAX_OF, HirType::U8),
    n(HirType::U16, "min", math_sym::U16_MIN_OF, HirType::U16),
    n(HirType::U16, "max", math_sym::U16_MAX_OF, HirType::U16),
    n(HirType::U32, "min", math_sym::U32_MIN_OF, HirType::U32),
    n(HirType::U32, "max", math_sym::U32_MAX_OF, HirType::U32),
    n(HirType::U64, "min", math_sym::U64_MIN_OF, HirType::U64),
    n(HirType::U64, "max", math_sym::U64_MAX_OF, HirType::U64),
    n(HirType::U8, "toHex", math_sym::U8_TO_HEX, HirType::String),
    n(HirType::U8, "toBin", math_sym::U8_TO_BIN, HirType::String),
    n(HirType::U16, "toHex", math_sym::U16_TO_HEX, HirType::String),
    n(HirType::U16, "toBin", math_sym::U16_TO_BIN, HirType::String),
    n(HirType::U32, "toHex", math_sym::U32_TO_HEX, HirType::String),
    n(HirType::U32, "toBin", math_sym::U32_TO_BIN, HirType::String),
    n(HirType::U64, "toHex", math_sym::U64_TO_HEX, HirType::String),
    n(HirType::U64, "toBin", math_sym::U64_TO_BIN, HirType::String),
    n(HirType::U8, "toString", sym::U8_TO_STRING, HirType::String),
    n(
        HirType::U16,
        "toString",
        sym::U16_TO_STRING,
        HirType::String,
    ),
    n(
        HirType::U32,
        "toString",
        sym::U32_TO_STRING,
        HirType::String,
    ),
    n(
        HirType::U64,
        "toString",
        sym::U64_TO_STRING,
        HirType::String,
    ),
    // char — the member surface of a Unicode scalar value. `fromI32` / `parse`
    // / `min` / `max` are producers with no receiver, so they stay `Char`
    // facades; these six are the operations *about* a `char`, and each names
    // the free function the `Char` facade delegates to.
    n(HirType::Char, "toI32", sym::CHAR_TO_I32, HirType::I32),
    n(
        HirType::Char,
        "toString",
        sym::CHAR_TO_STRING,
        HirType::String,
    ),
    n(HirType::Char, "isDigit", sym::CHAR_IS_DIGIT, HirType::Bool),
    n(
        HirType::Char,
        "isWhitespace",
        sym::CHAR_IS_WHITESPACE,
        HirType::Bool,
    ),
    n(
        HirType::Char,
        "toUpperCase",
        sym::CHAR_TO_UPPER_CASE,
        HirType::Char,
    ),
    n(
        HirType::Char,
        "toLowerCase",
        sym::CHAR_TO_LOWER_CASE,
        HirType::Char,
    ),
];

const fn m(name: &'static str, symbol: &'static str, ret: HirType) -> PrimitiveMethod {
    PrimitiveMethod { name, symbol, ret }
}

const fn n(
    receiver: HirType,
    name: &'static str,
    symbol: &'static str,
    ret: HirType,
) -> NumericMethod {
    NumericMethod {
        receiver,
        name,
        symbol,
        ret,
    }
}

/// Is `receiver` a type the primitive-method surface answers for at all?
///
/// `string` and every integer are admitted by kind (every integer carries the
/// intent methods, whether or not a row lists its width); any other receiver is
/// admitted when a [`NUMERIC_METHODS`] row names it.
///
/// The tables are shared so sema and the LSP cannot disagree about *what* a
/// receiver offers; this answers the question one step earlier — *whether* a
/// receiver is offered to them — and is shared for the same reason. Spelled
/// twice, the two copies drift in one direction only and silently: sema
/// resolves a method the LSP has stopped completing, which reads to the author
/// as the method not existing.
///
/// Answers for the type **as written**: a `Nullable` is not admitted, and the
/// peeling is the caller's, deliberately, because the two callers want
/// opposite things from `T | null`. Sema peels first — `T | null` and `T` are
/// the same pointer or scalar to the dispatcher, so `s?.toI32()` must resolve.
/// The LSP does not, and relies on the `false`: its `Nullable` arm sits after
/// this guard and would be unreachable if the guard swallowed the type,
/// leaving `s?.` completing nothing. Peeling here would satisfy the name and
/// break that caller.
pub fn admits_receiver(receiver: &HirType) -> bool {
    // Every integer carries the intent methods (`wrappingAdd`, …), whether or
    // not the numeric table lists a method for its width.
    matches!(receiver, HirType::String)
        || receiver.is_integer()
        || NUMERIC_METHODS.iter().any(|e| &e.receiver == receiver)
}

/// The method spelling a primitive-surface symbol came from, or `None` for a
/// symbol this surface does not mint.
///
/// A diagnostic reports the callee it resolved, and for a primitive method
/// that callee is `__stringToI32` — a name the author is *forbidden* to type
/// (E0002 reserves the `__` prefix) about a call they spelled `s.toI32()`.
/// The lookup goes through the table rather than through the spelling, so a
/// renamed symbol keeps naming the right method instead of falling back to
/// itself.
pub fn method_name_for_symbol(symbol: &str) -> Option<&'static str> {
    STRING_METHODS
        .iter()
        .map(|e| (e.symbol, e.name))
        .chain(NUMERIC_METHODS.iter().map(|e| (e.symbol, e.name)))
        .find(|(sym, _)| *sym == symbol)
        .map(|(_, name)| name)
}

/// Every method the primitive surface offers on `receiver`.
pub fn method_names(receiver: &HirType) -> impl Iterator<Item = &'static str> + '_ {
    let on_string = STRING_METHODS
        .iter()
        .filter(move |_| matches!(receiver, HirType::String))
        .map(|e| e.name);
    let on_number = NUMERIC_METHODS
        .iter()
        .filter(move |e| &e.receiver == receiver)
        .map(|e| e.name);
    on_string.chain(on_number)
}

/// The `(symbol, return type)` a `string` method lowers to, or `None` if
/// `method` is not part of the primitive-string surface.
pub fn string_method(method: &str) -> Option<(&'static str, HirType)> {
    STRING_METHODS
        .iter()
        .find(|e| e.name == method)
        .map(|e| (e.symbol, e.ret.clone()))
}

/// The `(symbol, return type)` a numeric / bool method on `receiver`
/// lowers to, or `None` if unsupported for that receiver.
pub fn numeric_method(receiver: &HirType, method: &str) -> Option<(&'static str, HirType)> {
    NUMERIC_METHODS
        .iter()
        .find(|e| &e.receiver == receiver && e.name == method)
        .map(|e| (e.symbol, e.ret.clone()))
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    /// The contract stated on [`admits_receiver`]: it answers for the type as
    /// written. The LSP's `Nullable` arm sits *after* the guard that calls
    /// this, so a `true` here would make that arm unreachable and leave a
    /// nullable receiver completing nothing — the failure is silent in both
    /// directions, which is why it is pinned rather than commented.
    #[test]
    fn test_admits_receiver_refuses_a_nullable_without_peeling() {
        assert!(admits_receiver(&HirType::String));
        assert!(!admits_receiver(&HirType::Nullable(Box::new(
            HirType::String
        ))));
        assert!(admits_receiver(&HirType::I64));
        assert!(!admits_receiver(&HirType::Nullable(Box::new(HirType::I64))));
    }

    /// A non-integer receiver no row names is not offered, and one a row names
    /// is. Every integer is offered by kind (the intent methods), so `unit`
    /// stands in as the receiver still without a row.
    #[test]
    fn test_admits_receiver_admits_every_integer_and_listed_rows() {
        assert!(admits_receiver(&HirType::F32));
        assert!(admits_receiver(&HirType::Char));
        assert!(admits_receiver(&HirType::U32));
        assert!(admits_receiver(&HirType::I8));
        assert!(!admits_receiver(&HirType::Unit));
    }

    /// The narrowed widths reach the members their neighbours have: `f32`
    /// carries the whole f64 surface, the unsigned widths carry `min` / `max`
    /// / `toString` / the radix renderers, and `char` carries its scalar
    /// conversions. Each of these reads `E0015 method not found` if its row
    /// goes missing — a silent loss, which is why the resolution is pinned.
    #[test]
    fn test_numeric_method_narrow_widths_resolve() {
        for name in [
            "sqrt",
            "pow",
            "floor",
            "ceil",
            "trunc",
            "round",
            "abs",
            "min",
            "max",
            "isNaN",
            "isFinite",
            "isInfinite",
            "sign",
            "toString",
        ] {
            assert!(
                numeric_method(&HirType::F32, name).is_some(),
                "f32.{name}() must resolve"
            );
        }
        for name in ["min", "max", "toString", "toHex", "toBin"] {
            for recv in [HirType::U8, HirType::U16, HirType::U32, HirType::U64] {
                assert!(
                    numeric_method(&recv, name).is_some(),
                    "{recv:?}.{name}() must resolve"
                );
            }
        }
        for name in [
            "toI32",
            "toString",
            "isDigit",
            "isWhitespace",
            "toUpperCase",
            "toLowerCase",
        ] {
            assert!(
                numeric_method(&HirType::Char, name).is_some(),
                "char.{name}() must resolve"
            );
        }
    }

    /// The absent operations are absent deliberately: an unsigned width has
    /// no sign to strip, so `abs` names no row — a call reads `E0015`, which
    /// is the honest answer rather than a method that returns its argument.
    #[test]
    fn test_numeric_method_unsigned_has_no_abs() {
        for recv in [HirType::U8, HirType::U16, HirType::U32, HirType::U64] {
            assert!(
                numeric_method(&recv, "abs").is_none(),
                "{recv:?}.abs() must not resolve — an unsigned value has no magnitude"
            );
        }
        assert!(numeric_method(&HirType::Char, "sqrt").is_none());
    }

    /// The table is keyed on exact receiver equality, which is the whole
    /// reason `min` needs one row per width: a single row would bind one
    /// stdlib signature and silently widen the other receiver into it.
    #[test]
    fn test_numeric_method_resolves_per_receiver_type() {
        assert!(numeric_method(&HirType::I32, "abs").is_some());
        assert!(numeric_method(&HirType::I64, "abs").is_some());
        assert!(numeric_method(&HirType::F64, "abs").is_some());
        assert!(
            numeric_method(&HirType::Bool, "abs").is_none(),
            "a bool has no magnitude"
        );
    }

    /// The return type is the table's own, not the receiver's — `round`
    /// narrows an `f64` to an `i64`, and stamping the receiver's type would
    /// hand codegen a mismatched call.
    #[test]
    fn test_numeric_method_return_type_is_not_the_receiver_type() {
        let (_, ret) = numeric_method(&HirType::F64, "round").expect("f64 has round");
        assert_eq!(ret, HirType::I64);
        let (_, ret) = numeric_method(&HirType::F64, "isNaN").expect("f64 has isNaN");
        assert_eq!(ret, HirType::Bool);
        let (_, ret) = numeric_method(&HirType::F64, "sqrt").expect("f64 has sqrt");
        assert_eq!(ret, HirType::F64);
    }

    /// A method nobody declared resolves to nothing, so the caller can fall
    /// through to its own diagnostic rather than reading a wrong answer.
    #[test]
    fn test_numeric_method_unknown_name_resolves_to_nothing() {
        assert!(numeric_method(&HirType::I32, "nosuchthing").is_none());
    }

    #[test]
    fn test_string_method_parses_into_each_numeric_width() {
        let (_, ret) = string_method("toI32").expect("string has toI32");
        assert_eq!(ret, HirType::I32);
        let (_, ret) = string_method("toI64").expect("string has toI64");
        assert_eq!(ret, HirType::I64);
        let (_, ret) = string_method("toF64").expect("string has toF64");
        assert_eq!(ret, HirType::F64);
        let (_, ret) = string_method("toBool").expect("string has toBool");
        assert_eq!(ret, HirType::Bool);
    }

    #[test]
    fn test_string_method_unknown_name_resolves_to_nothing() {
        assert!(string_method("nosuchthing").is_none());
    }

    /// `x.cbrt()` / `x.ln()` / `x.sin()` and the rest of the transcendentals
    /// resolve because each carries a table row. A row that goes missing does
    /// not fail loudly: the call degrades into `E0015 method not found`, which
    /// reads to the author as the method never having existed.
    #[test]
    fn test_numeric_method_transcendentals_resolve_on_f64() {
        for name in [
            "cbrt", "exp", "ln", "log2", "log10", "sin", "cos", "tan", "asin", "acos", "atan",
            "sinh", "cosh", "tanh",
        ] {
            assert!(
                numeric_method(&HirType::F64, name).is_some(),
                "f64.{name}() must resolve"
            );
        }
    }

    /// `x.sign()` stays in the `f64` domain; `truncToInt` / `floorToInt` /
    /// `ceilToInt` narrow to `i64` — the boundary the sanctioned float→int
    /// conversions live at.
    #[test]
    fn test_numeric_method_sign_and_int_conversions_have_the_right_return_type() {
        let (_, ret) = numeric_method(&HirType::F64, "sign").expect("f64 has sign");
        assert_eq!(ret, HirType::F64);
        for name in ["truncToInt", "floorToInt", "ceilToInt"] {
            let (_, ret) =
                numeric_method(&HirType::F64, name).unwrap_or_else(|| panic!("f64 has {name}"));
            assert_eq!(ret, HirType::I64);
        }
    }

    /// `absChecked` is the throwing sibling of `abs`: same receiver, same
    /// return type, distinct symbol — the two must not collapse to one row.
    #[test]
    fn test_numeric_method_abs_checked_is_distinct_from_abs() {
        let (abs_sym, _) = numeric_method(&HirType::I32, "abs").expect("i32 has abs");
        let (checked_sym, ret) =
            numeric_method(&HirType::I32, "absChecked").expect("i32 has absChecked");
        assert_ne!(abs_sym, checked_sym);
        assert_eq!(ret, HirType::I32);
        let (abs_sym, _) = numeric_method(&HirType::I64, "abs").expect("i64 has abs");
        let (checked_sym, ret) =
            numeric_method(&HirType::I64, "absChecked").expect("i64 has absChecked");
        assert_ne!(abs_sym, checked_sym);
        assert_eq!(ret, HirType::I64);
    }

    /// Radix rendering: `i32`/`i64` both get `toHex`/`toBin`, `toOct` is
    /// `i32`-only (the boxing surface it replaces never had an `i64` octal
    /// formatter, and this migration does not add one).
    #[test]
    fn test_numeric_method_radix_rendering_resolves_to_string() {
        for name in ["toHex", "toBin", "toOct"] {
            let (_, ret) =
                numeric_method(&HirType::I32, name).unwrap_or_else(|| panic!("i32 has {name}"));
            assert_eq!(ret, HirType::String);
        }
        for name in ["toHex", "toBin"] {
            let (_, ret) =
                numeric_method(&HirType::I64, name).unwrap_or_else(|| panic!("i64 has {name}"));
            assert_eq!(ret, HirType::String);
        }
        assert!(
            numeric_method(&HirType::I64, "toOct").is_none(),
            "the octal formatter is an i32-only row; the i64 receiver has \
             no `toOct` symbol to resolve to"
        );
    }

    /// One method name per receiver. A duplicate row would be resolved by
    /// declaration order — a silent choice between two symbols.
    #[test]
    fn test_primitive_method_rows_are_unique_per_receiver() {
        let mut seen = HashSet::new();
        for e in NUMERIC_METHODS {
            assert!(
                seen.insert((format!("{:?}", e.receiver), e.name)),
                "duplicate numeric row: {:?}.{}",
                e.receiver,
                e.name
            );
        }
        let mut names = HashSet::new();
        for e in STRING_METHODS {
            assert!(names.insert(e.name), "duplicate string row: {}", e.name);
        }
    }
}
