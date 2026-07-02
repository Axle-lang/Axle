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
//! the `native fn __stringX` declarations in `stdlib/axle/text/text.axle`.

use crate::HirType;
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
    m("length", sym::STRING_LENGTH, HirType::I32),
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
];

/// One numeric / bool primitive method, keyed by receiver type.
pub struct NumericMethod {
    pub receiver: HirType,
    pub name: &'static str,
    pub symbol: &'static str,
    pub ret: HirType,
}

/// The numeric / bool primitive method surface (`n.toString()`).
pub const NUMERIC_METHODS: &[NumericMethod] = &[
    n(HirType::I32, "toString", sym::I32_TO_STRING),
    n(HirType::I64, "toString", sym::I64_TO_STRING),
    n(HirType::F64, "toString", sym::F64_TO_STRING),
    n(HirType::Bool, "toString", sym::BOOL_TO_STRING),
];

const fn m(name: &'static str, symbol: &'static str, ret: HirType) -> PrimitiveMethod {
    PrimitiveMethod { name, symbol, ret }
}

const fn n(receiver: HirType, name: &'static str, symbol: &'static str) -> NumericMethod {
    NumericMethod {
        receiver,
        name,
        symbol,
        ret: HirType::String,
    }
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
