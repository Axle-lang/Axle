//! FFI symbol names for the primitive-receiver member dispatch
//! (`"abc".equals(x)` / the `"abc".length` property / `42.toString()`
//! etc.).
//!
//! `axle/text/text.axle` declares each as `extern "C" fn __stringX` /
//! `extern "C" fn __<ty>ToString` ; sema's
//! `expr::dispatch::calls::primitives` maps the Axle method name
//! (`"length"`, `"byteAt"`, `"toString"`) to the right symbol
//! through these constants. Single source of truth so a new
//! spelling lives in exactly one place across the codebase.

// ── String: length / emptiness ──────────────────────────────
pub const STRING_LENGTH: &str = "__stringLength";
pub const STRING_IS_EMPTY: &str = "__stringIsEmpty";
pub const STRING_IS_BLANK: &str = "__stringIsBlank";

// ── String: slicing ─────────────────────────────────────────
pub const STRING_SUBSTRING: &str = "__stringSubstring";
pub const STRING_SUBSTRING_FROM: &str = "__stringSubstringFrom";

// ── String: whitespace / case ───────────────────────────────
pub const STRING_TRIM: &str = "__stringTrim";
pub const STRING_TRIM_START: &str = "__stringTrimStart";
pub const STRING_TRIM_END: &str = "__stringTrimEnd";
pub const STRING_TO_LOWER_CASE: &str = "__stringToLowerCase";
pub const STRING_TO_UPPER_CASE: &str = "__stringToUpperCase";

// ── String: search ──────────────────────────────────────────
pub const STRING_STARTS_WITH: &str = "__stringStartsWith";
pub const STRING_ENDS_WITH: &str = "__stringEndsWith";
pub const STRING_CONTAINS: &str = "__stringContains";
pub const STRING_INDEX_OF: &str = "__stringIndexOf";
pub const STRING_LAST_INDEX_OF: &str = "__stringLastIndexOf";

// ── String: transformation ──────────────────────────────────
pub const STRING_REPLACE: &str = "__stringReplace";
pub const STRING_REPEAT: &str = "__stringRepeat";
pub const STRING_CONCAT: &str = "__stringConcat";
/// The mangled runtime symbol codegen actually declares for `a + b`
/// (`stdlib_symbol::mangle(mod_path::TEXT, fn_name::STRING_CONCAT_INTERNAL)`).
/// Held as a const so the codegen attribute catalogue can key on it without a
/// hand-typed literal (CONV-005); `stdlib_symbol`'s mangle test locks the value.
pub const STRING_CONCAT_MANGLED: &str = "__axle_stdlib_text___string_concat";
/// The mangled runtime symbols codegen declares for `s.repeat(n)` and the
/// decimal formatter behind `i64ToString`. Both allocate a fresh
/// `AxleString` buffer, so — like [`STRING_CONCAT_MANGLED`] — the codegen
/// attribute catalogue keys on them to stamp the producer attributes
/// (`noalias` / `nofree` / `willreturn`) LLVM needs to DSE a dead result
/// (CONV-005). Held as consts to avoid a hand-typed literal at the catalogue
/// site.
pub const STRING_REPEAT_MANGLED: &str = "__axle_stdlib_text___stringRepeat";
pub const TXT_FORMAT_DECIMAL_MANGLED: &str = "__axle_stdlib_text___txtFormatDecimal";
pub const STRING_REVERSE: &str = "__stringReverse";

// ── String: comparison ──────────────────────────────────────
pub const STRING_EQUALS: &str = "__stringEquals";
pub const STRING_EQUALS_IGNORE_CASE: &str = "__stringEqualsIgnoreCase";
pub const STRING_COMPARE: &str = "__stringCompare";

// ── String: character / byte access ─────────────────────────
pub const STRING_CHAR_AT: &str = "__stringCharAt";
/// Byte-offset indexer (returns 0..255 or -1 on OOB). Distinct
/// from `STRING_CHAR_AT` which walks codepoints — `byteAt` is the
/// hand-rolled-parser primitive for CSV / JSON / base64 / checksum
/// scanning the raw UTF-8 buffer.
pub const STRING_BYTE_AT: &str = "__stringByteAt";

// ── String: padding ─────────────────────────────────────────
pub const STRING_PAD_START: &str = "__stringPadStart";
pub const STRING_PAD_END: &str = "__stringPadEnd";

// ── String: hash ────────────────────────────────────────────
pub const STRING_HASH_CODE: &str = "__stringHashCode";

// ── Numeric .toString() entries ─────────────────────────────
//
// Routed by `try_numeric_method` for `i32 / i64 / f64 / f32 / bool` and the
// four unsigned widths. Each names a top-level function in `axle/text/text.axle`
// — `extern "C" fn __<ty>ToString` for the widths whose formatter is native,
// a pure-Axle `fn` for `f32` (which renders through the `f64` one) and for the
// unsigned widths (which need an unsigned formatter).
pub const I32_TO_STRING: &str = "__i32ToString";
pub const I64_TO_STRING: &str = "__i64ToString";
pub const F64_TO_STRING: &str = "__f64ToString";
pub const BOOL_TO_STRING: &str = "__boolToString";
/// `v.toString()` on an `f32` — renders through the `f64` formatter, since
/// every `f32` widens to `f64` exactly.
pub const F32_TO_STRING: &str = "__f32ToString";
/// `v.toString()` on the unsigned widths. Each names a top-level function in
/// `axle/text/text.axle`; the `u64` formatter is unsigned end to end, since a
/// value above `i64::MAX` has no signed rendering.
pub const U8_TO_STRING: &str = "__u8ToString";
pub const U16_TO_STRING: &str = "__u16ToString";
pub const U32_TO_STRING: &str = "__u32ToString";
pub const U64_TO_STRING: &str = "__u64ToString";

// ── `char` primitive-method entries ─────────────────────────
//
// The member surface of a `char` receiver — `c.toI32()` / `c.isDigit()` / … —
// routed by `try_numeric_method`. Each names a top-level free function in
// `axle/text/boxing.axle`, the `__`-prefixed body the `Char` facade also
// delegates to, so the method and the facade cannot answer differently.
pub const CHAR_TO_I32: &str = "__charToI32";
pub const CHAR_TO_STRING: &str = "__charToString";
pub const CHAR_IS_DIGIT: &str = "__charIsDigit";
pub const CHAR_IS_WHITESPACE: &str = "__charIsWhitespace";
pub const CHAR_TO_UPPER_CASE: &str = "__charToUpperCase";
pub const CHAR_TO_LOWER_CASE: &str = "__charToLowerCase";

#[cfg(test)]
mod tests {
    use super::*;

    /// Every constant carries the `__` internal-prefix the stdlib
    /// reserves for non-user-visible symbols, so user code calling
    /// e.g. `stringLength(s)` directly surfaces as
    /// `E0002 Undefined function`.
    #[test]
    fn every_symbol_carries_internal_prefix() {
        for s in [
            STRING_LENGTH,
            STRING_IS_EMPTY,
            STRING_IS_BLANK,
            STRING_SUBSTRING,
            STRING_SUBSTRING_FROM,
            STRING_TRIM,
            STRING_TRIM_START,
            STRING_TRIM_END,
            STRING_TO_LOWER_CASE,
            STRING_TO_UPPER_CASE,
            STRING_STARTS_WITH,
            STRING_ENDS_WITH,
            STRING_CONTAINS,
            STRING_INDEX_OF,
            STRING_LAST_INDEX_OF,
            STRING_REPLACE,
            STRING_REPEAT,
            STRING_CONCAT,
            STRING_REVERSE,
            STRING_EQUALS,
            STRING_EQUALS_IGNORE_CASE,
            STRING_COMPARE,
            STRING_CHAR_AT,
            STRING_BYTE_AT,
            STRING_PAD_START,
            STRING_PAD_END,
            STRING_HASH_CODE,
            I32_TO_STRING,
            I64_TO_STRING,
            F64_TO_STRING,
            BOOL_TO_STRING,
            F32_TO_STRING,
            U8_TO_STRING,
            U16_TO_STRING,
            U32_TO_STRING,
            U64_TO_STRING,
            CHAR_TO_I32,
            CHAR_TO_STRING,
            CHAR_IS_DIGIT,
            CHAR_IS_WHITESPACE,
            CHAR_TO_UPPER_CASE,
            CHAR_TO_LOWER_CASE,
        ] {
            assert!(
                s.starts_with("__"),
                "symbol must use internal prefix: {}",
                s
            );
        }
    }
}
