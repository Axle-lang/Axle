//! `r.start` / `r.end` / `r.inclusive` on a range value: one field of the
//! `{ start, end, inclusive }` struct a range materialises as.

use axle_diagnostics::Span;
use axle_hir_core::naming::{RANGE_FIELD_NAMES, RANGE_INCLUSIVE_FIELD};
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirExpr, HirExprKind};

use crate::hir_builder::ctx::LowerCtx;

/// The position of `field` among a range value's fields, when `ty` is a range.
pub(super) fn range_field_index(ty: &HirType, field: &str) -> Option<FieldIndex> {
    if !matches!(ty, HirType::Range(_)) {
        return None;
    }
    RANGE_FIELD_NAMES
        .iter()
        .position(|name| *name == field)
        .map(FieldIndex::at)
}

/// `range.<field>` — one field of the `{ start, end, inclusive }` a range value
/// materialises as.
///
/// Built as the [`HirExprKind::TupleAccess`] the same layout already answers:
/// codegen extracts field `index` of a range value's struct, so no accessor of
/// its own is needed. The first two fields have the element's type, the third
/// is a `bool`; `RANGE_FIELD_NAMES` is the order of all three.
pub(super) fn range_field_access(
    ctx: &mut LowerCtx,
    receiver: HirExpr,
    index: FieldIndex,
    span: Span,
) -> HirExpr {
    let Some(element) = receiver.ty.range_elem().cloned() else {
        return ctx.make_error(span, HirType::Error);
    };
    let ty = match index == RANGE_INCLUSIVE_FIELD {
        true => HirType::Bool,
        false => element,
    };
    ctx.make_expr(
        span,
        ty,
        HirExprKind::TupleAccess {
            base: Box::new(receiver),
            index,
        },
    )
}
