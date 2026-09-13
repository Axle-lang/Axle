//! Which *place* an expression names, when a lowerer needs the stamped fact
//! about that place rather than the expression's value.
//!
//! The rest of this folder reads a fact off a node the caller already
//! identified — `read::class::inlined_child(cg, ty, index)` is asked about a
//! `(class, field)` pair the caller has in hand. A statement lowerer does not:
//! it is handed one `HirExpr` and has to recover the pair before it can ask.
//!
//! That recovery is a **variant unpacking**, not a decision — the answer still
//! comes from `inline_fields`, and an expression that names no field takes the
//! ordinary path. It lives here, in the reading surface, so the statement
//! dispatcher stays a routing table and the lowerer that acts on the answer is
//! the one that asks the question.

use axle_hir::{HirExpr, HirExprKind, TypeId};

use super::class;
use crate::hir_codegen::ProgramCodegen;

/// The class stored **inside** its parent that `expr` names, or `None` when
/// `expr` names something else — a field left behind a pointer, an array
/// element, a local.
///
/// The one caller is the release path: a sub-object has no allocation of its
/// own, so a `free` of it must emit nothing. Handing `free` the GEP would pass
/// an interior pointer to the allocator.
pub(in crate::hir_codegen) fn inlined_field(
    cg: &ProgramCodegen<'_, '_>,
    expr: &HirExpr,
) -> Option<TypeId> {
    match &expr.kind {
        HirExprKind::Field(f) => class::inlined_child(cg, f.origin, f.index),
        _ => None,
    }
}
