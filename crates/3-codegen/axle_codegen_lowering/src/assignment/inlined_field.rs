//! A write to a field whose child sema folded into its parent.
//!
//! Entry: the receiver, the field and a value the `field_inline` gate promised
//! is a fresh `new Child(…)`. Exit: the child is constructed in the
//! sub-object's storage and the sub-object's address is the expression's value.

use axle_hir::expr::{HirExpr, HirExprKind};

use axle_codegen_llvm_kernel::ir::Value;

use super::after_store;
use super::lvalue::{self, FieldRef};
use crate::error::{internal_err, msg, CodegenError};
use crate::{allocation, ProgramCodegen};

/// Writes to a field whose child sema folded **into** its parent
/// (`inline_fields`): constructs the child in the sub-object's storage instead
/// of allocating one and storing a pointer to it.
///
/// The field is a `%T.Child` in the parent, so there is no pointer to store, and
/// the gate that chose this field guarantees the assigned value is a fresh
/// `new Child(…)`, and `field_inline` has cleared the finalizer an arena child
/// would have registered, the parent's own teardown covering the sub-object. Running the allocation pipeline's initialisation half over
/// the GEP makes the sub-object indistinguishable from the separate object it
/// replaces.
///
/// Unpacking the allocation variant is why this file is a declared variant
/// unpacker, not a shape decision. Any other shape means the
/// `field_inline` promise broke upstream and is an internal error, not a
/// different lowering. `SharedAlloc` lands in that arm on purpose: a `Shared<T>`
/// field is refcounted and never inlinable.
pub(super) fn assign_into_inlined_field<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    receiver: &HirExpr,
    field: FieldRef,
    value: &HirExpr,
) -> Result<Value<'ctx>, CodegenError> {
    let origin = field.origin;
    let dest_addr = lvalue::field_place_ptr(cg, receiver, field)?;
    let site = match &value.kind {
        HirExprKind::HeapAlloc(a) | HirExprKind::StackAlloc(a) => allocation::AllocSite::new(a),
        HirExprKind::ArenaAlloc(a) => allocation::AllocSite::arena(a),
        _ => return Err(internal_err(msg::inlined_field_write_is_not_fresh(origin))),
    };
    allocation::construct_in_place(cg, dest_addr.ptr(), site)?;
    after_store::invalidate_after_in_place_construct(cg);
    // The sub-object's address is its value, as for a read of the field, so
    // `let w = (p.a = new Wrap(1))` and a later `p.a` name one location.
    Ok(dest_addr.ptr().into())
}
