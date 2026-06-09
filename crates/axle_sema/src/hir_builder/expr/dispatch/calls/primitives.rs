//! Primitive-receiver method dispatch — `"abc".length()` /
//! `"abc".equals(x)` / … as if `string` were an object.
//!
//! `string` is a primitive type (HirType::String) — it has no
//! method table on `HirTypeDef::Class`. To make `s.method(args)`
//! work without changing the type system, the dispatcher routes
//! the call to an already-existing stdlib free function and
//! passes the receiver as the first argument :
//!
//! ```text
//!     "abc".length()        ⇒  stringLength("abc")
//!     "abc".equals(other)   ⇒  stringEquals("abc", other)
//! ```
//!
//! The stdlib `axle/text/text.axle` already declares those `stringX`
//! free functions; we just need to pull them into scope through the
//! same `stdlib_class::synthesize` path that `string_concat` uses.

use super::signature;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::stdlib_class;
use axle_common::abi::stdlib_text as text_sym;
use axle_diagnostics::Span;
use axle_hir::{HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirType};

/// Method-name → `(stringX free fn, return type)`. The fn name is
/// looked up against the stdlib metadata via
/// `stdlib_class::synthesize` so the user doesn't have to
/// `use std::text::*`. RHS symbols live in
/// `axle_common::abi::stdlib_text` — single source of truth shared
/// with the `native fn __stringX` declarations in
/// `stdlib/axle/text/text.axle`.
fn lookup_string_method(method: &str) -> Option<(&'static str, HirType)> {
    Some(match method {
        // ── Length / emptiness ─────────────────────────────
        "length" => (text_sym::STRING_LENGTH, HirType::I32),
        "isEmpty" => (text_sym::STRING_IS_EMPTY, HirType::Bool),
        "isBlank" => (text_sym::STRING_IS_BLANK, HirType::Bool),
        // ── Slicing ────────────────────────────────────────
        "substring" => (text_sym::STRING_SUBSTRING, HirType::String),
        "substringFrom" => (text_sym::STRING_SUBSTRING_FROM, HirType::String),
        // ── Whitespace / case ──────────────────────────────
        "trim" => (text_sym::STRING_TRIM, HirType::String),
        "trimStart" => (text_sym::STRING_TRIM_START, HirType::String),
        "trimEnd" => (text_sym::STRING_TRIM_END, HirType::String),
        "toLowerCase" => (text_sym::STRING_TO_LOWER_CASE, HirType::String),
        "toUpperCase" => (text_sym::STRING_TO_UPPER_CASE, HirType::String),
        // ── Search ─────────────────────────────────────────
        "startsWith" => (text_sym::STRING_STARTS_WITH, HirType::Bool),
        "endsWith" => (text_sym::STRING_ENDS_WITH, HirType::Bool),
        "contains" => (text_sym::STRING_CONTAINS, HirType::Bool),
        "indexOf" => (text_sym::STRING_INDEX_OF, HirType::I32),
        "lastIndexOf" => (text_sym::STRING_LAST_INDEX_OF, HirType::I32),
        // ── Transformation ─────────────────────────────────
        "replace" => (text_sym::STRING_REPLACE, HirType::String),
        "repeat" => (text_sym::STRING_REPEAT, HirType::String),
        "concat" => (text_sym::STRING_CONCAT, HirType::String),
        "reverse" => (text_sym::STRING_REVERSE, HirType::String),
        // ── Comparison ─────────────────────────────────────
        "equals" => (text_sym::STRING_EQUALS, HirType::Bool),
        "equalsIgnoreCase" => (text_sym::STRING_EQUALS_IGNORE_CASE, HirType::Bool),
        "compareTo" => (text_sym::STRING_COMPARE, HirType::I32),
        // ── Character access ───────────────────────────────
        // `charAt` and `charCodeAt` share the same FFI symbol —
        // both walk codepoints; `charCodeAt` is the conventional
        // alias.
        "charAt" => (text_sym::STRING_CHAR_AT, HirType::I32),
        "charCodeAt" => (text_sym::STRING_CHAR_AT, HirType::I32),
        // Raw byte at byte-offset `i` (not codepoint): 0..255 or -1
        // out of range. Hand-rolled parsers walk the underlying
        // UTF-8 buffer with this — as in text/csv, text/json,
        // text/checksum.
        "byteAt" => (text_sym::STRING_BYTE_AT, HirType::I32),
        // ── Padding ────────────────────────────────────────
        "padStart" => (text_sym::STRING_PAD_START, HirType::String),
        "padEnd" => (text_sym::STRING_PAD_END, HirType::String),
        // ── Hash ───────────────────────────────────────────
        "hashCode" => (text_sym::STRING_HASH_CODE, HirType::I32),
        _ => return None,
    })
}

/// Method-name → `(toString-style free fn, return type)` keyed by
/// numeric / bool receiver type. Lets user code write `n.toString()`
/// where `n : i32` and have it route to `i32ToString(n)`, matching
/// the existing free-fn surface in `std/text`.
fn lookup_numeric_method(receiver_ty: &HirType, method: &str) -> Option<(&'static str, HirType)> {
    if method != "toString" {
        return None;
    }
    Some(match receiver_ty {
        HirType::I32 => (text_sym::I32_TO_STRING, HirType::String),
        HirType::I64 => (text_sym::I64_TO_STRING, HirType::String),
        HirType::F64 => (text_sym::F64_TO_STRING, HirType::String),
        HirType::Bool => (text_sym::BOOL_TO_STRING, HirType::String),
        _ => return None,
    })
}

/// Try to lower `receiver.method(args)` as a stdlib free-function
/// call when `receiver.ty == HirType::String`. Returns `None` if
/// the method isn't part of the primitive-string surface — caller
/// falls through to the regular `method_not_found` path.
pub(super) fn try_string_method(
    ctx: &mut LowerCtx,
    receiver: HirExpr,
    method: &str,
    method_span: Span,
    extra_args: Vec<HirExpr>,
    span: Span,
) -> Option<HirExpr> {
    let (fn_name, ret_ty) = lookup_string_method(method)?;
    lower_to_free_fn(
        ctx,
        receiver,
        fn_name,
        ret_ty,
        extra_args,
        span,
        method_span,
    )
}

/// Try to lower `receiver.method(args)` for numeric / bool receivers
/// (`i32`, `i64`, `f64`, `bool`). Currently covers `toString()`. Same
/// shape as [`try_string_method`] — caller falls through to the
/// regular `method_not_found` diagnostic on miss.
pub(super) fn try_numeric_method(
    ctx: &mut LowerCtx,
    receiver: HirExpr,
    method: &str,
    method_span: Span,
    extra_args: Vec<HirExpr>,
    span: Span,
) -> Option<HirExpr> {
    let (fn_name, ret_ty) = lookup_numeric_method(&receiver.ty, method)?;
    lower_to_free_fn(
        ctx,
        receiver,
        fn_name,
        ret_ty,
        extra_args,
        span,
        method_span,
    )
}

fn lower_to_free_fn(
    ctx: &mut LowerCtx,
    receiver: HirExpr,
    fn_name: &str,
    ret_ty: HirType,
    extra_args: Vec<HirExpr>,
    span: Span,
    callee_span: Span,
) -> Option<HirExpr> {
    // Pull the stdlib helper into scope (no-op if already there).
    stdlib_class::synthesize(ctx, fn_name, span);
    // If the stdlib metadata didn't ship the helper (bootstrap /
    // test harness without prelude), bail and let the regular
    // method dispatch surface `method_not_found`.
    let fid = ctx.naming.ids.lookup_function(fn_name)?;
    let mut hir_args = Vec::with_capacity(1 + extra_args.len());
    hir_args.push(receiver);
    hir_args.extend(extra_args);
    // Reuse the regular call-site signature pass so each argument is
    // wrapped in an implicit-widening `Cast` against the resolved
    // helper's declared param types. Without it a method like
    // `s.byteAt(0)` would pass an `i32` literal into the native
    // `__stringByteAt(string, i64)` slot — codegen then emits an
    // `i32` argument against an `i64` declaration (invalid IR caught
    // by `module.verify()`).
    signature::check_call_signature(ctx, fid, &mut hir_args, span);
    Some(ctx.make_expr(
        span,
        ret_ty,
        HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Function(fid),
            args: hir_args,
            callee_span,
            effect: Default::default(),
        }),
    ))
}
