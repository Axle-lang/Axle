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

use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::stdlib_class;
use axle_diagnostics::Span;
use axle_hir::{HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirType};

/// Method-name → `(stringX free fn, return type)`. The fn name is
/// looked up against the stdlib metadata via
/// `stdlib_class::synthesize` so the user doesn't have to
/// `use std::text::*`.
fn lookup_string_method(method: &str) -> Option<(&'static str, HirType)> {
    Some(match method {
        // ── Length / emptiness ─────────────────────────────
        "length" => ("__stringLength", HirType::I32),
        "isEmpty" => ("__stringIsEmpty", HirType::Bool),
        "isBlank" => ("__stringIsBlank", HirType::Bool),
        // ── Slicing ────────────────────────────────────────
        "substring" => ("__stringSubstring", HirType::String),
        "substringFrom" => ("__stringSubstringFrom", HirType::String),
        // ── Whitespace / case ──────────────────────────────
        "trim" => ("__stringTrim", HirType::String),
        "trimStart" => ("__stringTrimStart", HirType::String),
        "trimEnd" => ("__stringTrimEnd", HirType::String),
        "toLowerCase" => ("__stringToLowerCase", HirType::String),
        "toUpperCase" => ("__stringToUpperCase", HirType::String),
        // ── Search ─────────────────────────────────────────
        "startsWith" => ("__stringStartsWith", HirType::Bool),
        "endsWith" => ("__stringEndsWith", HirType::Bool),
        "contains" => ("__stringContains", HirType::Bool),
        "indexOf" => ("__stringIndexOf", HirType::I32),
        "lastIndexOf" => ("__stringLastIndexOf", HirType::I32),
        // ── Transformation ─────────────────────────────────
        "replace" => ("__stringReplace", HirType::String),
        "repeat" => ("__stringRepeat", HirType::String),
        "concat" => ("__stringConcat", HirType::String),
        "reverse" => ("__stringReverse", HirType::String),
        // ── Comparison ─────────────────────────────────────
        "equals" => ("__stringEquals", HirType::Bool),
        "equalsIgnoreCase" => ("__stringEqualsIgnoreCase", HirType::Bool),
        "compareTo" => ("__stringCompare", HirType::I32),
        // ── Character access ───────────────────────────────
        "charAt" => ("__stringCharAt", HirType::I32),
        "charCodeAt" => ("__stringCharAt", HirType::I32),
        // ── Padding ────────────────────────────────────────
        "padStart" => ("__stringPadStart", HirType::String),
        "padEnd" => ("__stringPadEnd", HirType::String),
        // ── Hash ───────────────────────────────────────────
        "hashCode" => ("__stringHashCode", HirType::I32),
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
        HirType::I32 => ("__i32ToString", HirType::String),
        HirType::I64 => ("__i64ToString", HirType::String),
        HirType::F64 => ("__f64ToString", HirType::String),
        HirType::Bool => ("__boolToString", HirType::String),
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
    extra_args: Vec<HirExpr>,
    span: Span,
) -> Option<HirExpr> {
    let (fn_name, ret_ty) = lookup_string_method(method)?;
    lower_to_free_fn(ctx, receiver, fn_name, ret_ty, extra_args, span)
}

/// Try to lower `receiver.method(args)` for numeric / bool receivers
/// (`i32`, `i64`, `f64`, `bool`). Currently covers `toString()`. Same
/// shape as [`try_string_method`] — caller falls through to the
/// regular `method_not_found` diagnostic on miss.
pub(super) fn try_numeric_method(
    ctx: &mut LowerCtx,
    receiver: HirExpr,
    method: &str,
    extra_args: Vec<HirExpr>,
    span: Span,
) -> Option<HirExpr> {
    let (fn_name, ret_ty) = lookup_numeric_method(&receiver.ty, method)?;
    lower_to_free_fn(ctx, receiver, fn_name, ret_ty, extra_args, span)
}

fn lower_to_free_fn(
    ctx: &mut LowerCtx,
    receiver: HirExpr,
    fn_name: &str,
    ret_ty: HirType,
    extra_args: Vec<HirExpr>,
    span: Span,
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
    Some(ctx.make_expr(
        span,
        ret_ty,
        HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Function(fid),
            args: hir_args,
        }),
    ))
}
