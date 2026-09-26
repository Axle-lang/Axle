//! What a declaration's annotations decided about the function they head.
//!
//! One `&[Annotation]` list answers every question here, so they are resolved
//! together and travel together — a caller that has one has all of them, and
//! threading them positionally would put two same-shaped values side by side at
//! every call site (CONV-014/015).

use axle_ast::declaration::Annotation;
use axle_hir::{FpMode, Heat};

use super::{axis, upsert_role};
use crate::hir_builder::annotation::{FLOAT, HEAT};
use crate::hir_builder::ctx::LowerCtx;

/// The annotation-decided facts a `HirFunction` carries.
#[derive(Debug, Default, Clone, Copy)]
pub(in super::super) struct Declared {
    /// Floating-point mode from `@float(…)`: `Contract` (fma fusion, nothing
    /// else) when none is written. Read by codegen's fast-math flag stampers.
    pub(in super::super) fp_mode: FpMode,
    /// The part this method declared it plays in its container's
    /// lookup-then-update, from `@upsert("…")`. `hir_passes::upsert_idiom`
    /// reads the role off the function; it has no other way to know.
    pub(in super::super) upsert_role: Option<axle_hir::UpsertRole>,
    /// From `@heat(…)`, `Unmarked` when none is written. `hir_analyses::cold_fn`
    /// and `inline_decision` read it off the function.
    pub(in super::super) heat: Heat,
}

/// Resolve every annotation-decided fact for one declaration.
///
/// `@link(symbol = …)` is deliberately not among them: it is resolved only on the free
/// / native path, because a class method's symbol comes from the class mangling
/// instead. Folding it in here would silently start honouring it on methods.
pub(in super::super) fn resolve(ctx: &mut LowerCtx, annotations: &[Annotation]) -> Declared {
    Declared {
        fp_mode: axis::resolve(ctx, annotations, FLOAT).unwrap_or_default(),
        upsert_role: upsert_role::resolve_upsert_role(ctx, annotations),
        heat: axis::resolve(ctx, annotations, HEAT).unwrap_or_default(),
    }
}
