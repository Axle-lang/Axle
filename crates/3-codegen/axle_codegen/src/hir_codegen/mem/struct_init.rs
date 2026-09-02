//! `StructName { field: value, ... }` lowering — alloca-and-populate.

use crate::error::CodegenError;
use crate::hir_codegen::expr::numeric::coerce_numeric;
use crate::hir_codegen::read;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;
use axle_hir::{HirFieldInit, TypeId};
use inkwell::types::BasicType;
use inkwell::values::BasicValueEnum;

/// `StructName { field: value, ... }` — allocate, populate in
/// declared order, load the resulting struct value.
pub(in crate::hir_codegen) fn struct_init<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ty: TypeId,
    fields: &[HirFieldInit],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let st = cg.resolve_struct_type(ty)?;
    let alloca = cg.build_entry_alloca(st.as_basic_type_enum(), labels::LL_STRUCT_INIT)?;
    // Zero-init the alloca so fields not explicitly set in the literal
    // (e.g. `Foo { a: 1 }` where `Foo` also has `b`) read as zero
    // instead of indeterminate stack memory.
    cg.emit_memset_zero(alloca, st)?;
    for f in fields {
        let v = cg.lower_expr(&f.value)?;
        let v = widen_to_field(cg, ty, f.index, v)?;
        // Shift past the class `__type_id` header (no-op for structs,
        // which are the usual `Foo { … }` literal target).
        let idx = cg.phys_field_index(ty, f.index);
        // Through the kernel's checked store, which asks the struct what the
        // field holds and refuses a value of another shape. Only the width is
        // adapted above: a value widening into a `T | null` field arrives
        // already wrapped, because `coerce::into_slot` stamps that cast in
        // sema. This is the guard that says so — a bare `T` reaching a tagged
        // `{ i1, T }` field used to be stored raw, landing on the present flag
        // and leaving the value at 0, with nothing red.
        cg.ir()
            .store_field(st, alloca, idx, v, &labels::ll_struct_init_gep(idx))?;
    }
    cg.ir()
        .load(st.as_basic_type_enum(), alloca, labels::LL_STRUCT_LOAD)
        .map_err(Into::into)
}

/// Reconcile an initialiser's width with the **declared** field type.
///
/// Assignability widens, so `stamp : i64` accepts an `i32` expression and
/// nothing between sema and here changes its width. A `let` and an assignment
/// each reconcile that against the slot they store into; a field literal is
/// the third position where a value crosses into a declared slot, and it
/// reconciles it through the same helper rather than a third spelling of it.
///
/// The **declaration** is what is asked, not the initialiser's own type: the
/// initialiser's type is the narrower side of exactly the mismatch being
/// reconciled, so reading it would make the coercion a no-op.
///
/// A field the declaration cannot answer for is passed through untouched. That
/// runs conservative *towards a refusal*: an unadapted value meets the kernel's
/// checked store and fails the build with both shapes named, where guessing a
/// conversion would write bytes at a width nothing verified.
fn widen_to_field<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    host: TypeId,
    logical: u32,
    v: BasicValueEnum<'ctx>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    match read::class::field_type(cg, host, logical) {
        Some(field_ty) => coerce_numeric(cg, v, field_ty),
        None => Ok(v),
    }
}
