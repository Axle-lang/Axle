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
//!
//! [`local_storage`] unpacks the one shape a lowerer cannot address otherwise:
//! the storage a `match` scrutinee names. Nothing is derived — the stamp that
//! asked for it names the binder, not the place.

use axle_hir::{HirExpr, HirExprKind, HirIndexExpr, HirType, LocalId};

use super::class;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::ProgramCodegen;

/// The local a `match` scrutinee names, when it is a bare `Local` — the
/// storage a stamped payload-binder move has to clear.
///
/// `None` for every other shape. The sema stamp that asks for this covers only
/// a local, so a miss alongside a stamped binder is a compiler fault the caller
/// reports rather than a shape to fall back on.
pub(in crate::hir_codegen) fn local_storage(expr: &HirExpr) -> Option<LocalId> {
    match &expr.kind {
        HirExprKind::Local(id) => Some(*id),
        _ => None,
    }
}

/// Refuses a release operand that names a class stored **inside** its parent.
///
/// A sub-object has no allocation of its own: `hir_analyses::field_inline`
/// deletes every release statement over one, so reaching a lowerer with one is
/// a fault upstream, and lowering it would hand the allocator an interior
/// pointer.
pub(in crate::hir_codegen) fn refuse_inlined_release(
    cg: &ProgramCodegen<'_, '_>,
    operand: &HirExpr,
) -> Result<(), CodegenError> {
    let HirExprKind::Field(f) = &operand.kind else {
        return Ok(());
    };
    match class::inlined_child(cg, f.origin, f.index) {
        Some(child) => Err(internal_err(msg::release_of_inlined_field(child))),
        None => Ok(()),
    }
}

/// The indexed access `expr` is, or `None` when it is any other shape.
pub(in crate::hir_codegen) fn indexed_element(expr: &HirExpr) -> Option<&HirIndexExpr> {
    match &expr.kind {
        HirExprKind::Index(ix) => Some(ix),
        _ => None,
    }
}

/// Whether `expr` names a parameter sema proved `Borrows`: it never received a
/// co-ownership bump, so a count operation on it is net zero and is skipped.
pub(in crate::hir_codegen) fn is_borrowed_param(
    cg: &ProgramCodegen<'_, '_>,
    expr: &HirExpr,
) -> bool {
    match &expr.kind {
        HirExprKind::Param(id) => cg.param_is_borrows(*id),
        _ => false,
    }
}

/// Whether `expr` names a struct **stored inline in an array element**:
/// `arr[i]` itself, or a struct-typed field chain rooted at one.
///
/// A field read takes the place path only for such a receiver — addressing the
/// element in the array's own storage rather than loading it whole and
/// spilling a copy to read one member. Every level above the index must answer
/// `struct` from the type table: a class there is a pointer, and the value path
/// is the one that loads a pointer before addressing through it.
pub(in crate::hir_codegen) fn is_inline_struct_element(
    cg: &ProgramCodegen<'_, '_>,
    expr: &HirExpr,
) -> bool {
    let is_struct = matches!(&expr.ty, HirType::User(id) if cg.hir.is_struct_type(*id));
    is_struct
        && match &expr.kind {
            HirExprKind::Index(_) => true,
            HirExprKind::Field(f) => is_inline_struct_element(cg, &f.receiver),
            _ => false,
        }
}
