//! What a declaration's annotations decided about the function they head.
//!
//! One `&[Annotation]` list answers every question here, so they are resolved
//! together and travel together — a caller that has one has all of them, and
//! threading them positionally would put two same-shaped values side by side at
//! every call site (CONV-014/015).

use axle_ast::declaration::Annotation;
use axle_diagnostics::Span;

use super::{fp_mode, upsert_role};
use crate::hir_builder::ctx::LowerCtx;

/// The annotation-decided facts a `HirFunction` carries.
#[derive(Debug, Default, Clone, Copy)]
pub(in super::super) struct Declared {
    /// Floating-point contraction mode from `@fast` / `@strict`. `Contract`
    /// (fma fusion, nothing else) when neither was written; `@fast` opts the
    /// whole function into `reassoc`/`nnan`/…, `@strict` pins strict IEEE-754.
    /// Read by codegen's fast-math flag stampers.
    pub(in super::super) fp_mode: axle_hir::FpMode,
    /// The part this method declared it plays in its container's
    /// lookup-then-update, from `@upsert("…")`. `hir_passes::upsert_idiom`
    /// reads the role off the function; it has no other way to know.
    pub(in super::super) upsert_role: Option<axle_hir::UpsertRole>,
}

/// Resolve every annotation-decided fact for one declaration.
///
/// `@link_name` is deliberately not among them: it is resolved only on the free
/// / native path, because a class method's symbol comes from the class mangling
/// instead. Folding it in here would silently start honouring it on methods.
pub(in super::super) fn resolve(
    ctx: &mut LowerCtx,
    annotations: &[Annotation],
    span: Span,
) -> Declared {
    Declared {
        fp_mode: fp_mode::resolve_fp_mode(ctx, annotations, span),
        upsert_role: upsert_role::resolve_upsert_role(ctx, annotations),
    }
}
