//! Canonical primitive-receiver method surface — the **single source of
//! truth** shared by sema's primitive method dispatcher
//! (`axle_sema::hir_builder::…::primitives`) and the LSP's member
//! completion (`axle_lsp::completion::members`).
//!
//! `string` / numeric primitives carry no `HirTypeDef` method table; a
//! `receiver.method(args)` call is lowered to the stdlib free function
//! named here, with the receiver passed as its first argument. Both the
//! dispatcher (which resolves a call) and the LSP (which enumerates the
//! surface for completion) read these tables, so the two can never drift.
//! The RHS symbols live in [`axle_common::abi::stdlib_text`], shared with
//! the `extern "C" fn __stringX` declarations in `stdlib/axle/text/text.axle`.

use crate::HirType;
use axle_common::abi::stdlib_math as math_sym;
use axle_common::abi::stdlib_text as sym;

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
    // string rather than off the type being produced. Each throws
    // `ParseException`, which the resolved stdlib function declares and the
    // call inherits — the enclosing function needs `! ParseException` or a
    // `try`, exactly as for a written-out `parseI32(s)`.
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
/// stand for two signatures. `f32` and the unsigned widths are absent because
/// no row names them: [`admits_receiver`] derives admission from this table,
/// so adding the rows is the whole edit — there is no second gate to update.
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
    matches!(receiver, HirType::String) || NUMERIC_METHODS.iter().any(|e| &e.receiver == receiver)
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

    /// A receiver no row names is not offered — the property that makes
    /// adding a row the whole edit for a new width.
    #[test]
    fn test_admits_receiver_refuses_a_width_no_row_names() {
        assert!(!admits_receiver(&HirType::F32));
        assert!(!admits_receiver(&HirType::U32));
    }

    use super::{numeric_method, string_method, NUMERIC_METHODS, STRING_METHODS};
    use crate::HirType;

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
    /// resolve now that they carry a table row — this is the regression a
    /// missing row degrades into `E0015 method not found` for.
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
            "i64 never had an octal formatter on the boxing facade; this \
             migration ports the existing surface, it does not extend it"
        );
    }

    /// One method name per receiver. A duplicate row would be resolved by
    /// declaration order — a silent choice between two symbols.
    #[test]
    fn test_primitive_method_rows_are_unique_per_receiver() {
        let mut seen = std::collections::HashSet::new();
        for e in NUMERIC_METHODS {
            assert!(
                seen.insert((format!("{:?}", e.receiver), e.name)),
                "duplicate numeric row: {:?}.{}",
                e.receiver,
                e.name
            );
        }
        let mut names = std::collections::HashSet::new();
        for e in STRING_METHODS {
            assert!(names.insert(e.name), "duplicate string row: {}", e.name);
        }
    }
}
