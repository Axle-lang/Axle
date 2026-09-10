//! `@fast` / `@strict` floating-point annotation → [`axle_hir::FpMode`].
//!
//! Bare marker annotations (no args): `@fast` opts the function into
//! relaxed fast-math (`reassoc`/`nnan`/…), `@strict` pins strict
//! IEEE-754, neither keeps the default `Contract` (fma fusion only).
//! Read at function conversion and threaded into the `HirFunction`
//! builder; codegen's fast-math stampers read the resulting field.

use axle_ast::declaration::Annotation;
use axle_diagnostics::Span;
use axle_hir::FpMode;

use super::super::ctx::LowerCtx;
use crate::error::SemanticError;

/// Resolve the `@fast` / `@strict` annotations to an [`FpMode`]. Neither
/// present → `Contract` (the safe default); both present → a conflict
/// reported on `ctx` (E0001), falling back to `Contract`.
pub(super) fn resolve_fp_mode(
    ctx: &mut LowerCtx,
    annotations: &[Annotation],
    span: Span,
) -> FpMode {
    let mut fast = false;
    let mut strict = false;
    for a in annotations {
        match a.name.as_str() {
            "fast" => fast = true,
            "strict" => strict = true,
            _ => {}
        }
    }
    match (fast, strict) {
        (true, true) => {
            ctx.err(SemanticError::conflicting_fp_mode(span));
            FpMode::Contract
        }
        (true, false) => FpMode::Fast,
        (false, true) => FpMode::Strict,
        (false, false) => FpMode::Contract,
    }
}
