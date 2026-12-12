//! `StructName { field: value, ... }` lowering — alloca-and-populate.

use axle_hir_core::ids::TypeId;

use axle_hir::expr::HirFieldInit;

use axle_codegen_llvm_kernel::ir::Value;

use crate::error::CodegenError;
use crate::labels;
use crate::ProgramCodegen;

/// `StructName { field: value, ... }` — allocate, populate in
/// declared order, load the resulting struct value.
pub(crate) fn struct_init<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ty: TypeId,
    fields: &[HirFieldInit],
) -> Result<Value<'ctx>, CodegenError> {
    let st = cg.resolve_struct_type(ty)?;
    let alloca = cg.entry_slot(st.into(), labels::LL_STRUCT_INIT)?;
    // Zero-init the alloca so fields not explicitly set in the literal
    // (e.g. `Foo { a: 1 }` where `Foo` also has `b`) read as zero
    // instead of indeterminate stack memory.
    cg.emit_memset_zero(alloca.ptr(), st)?;
    for f in fields {
        let v = cg.lower_expr(&f.value)?;
        let idx = cg.phys_field_index(ty, f.index);
        // Through the kernel's checked store. Sema lowered the value against
        // the field (`coerce::into_slot`): it arrives at the field's width and,
        // for a `T | null` field, already wrapped.
        cg.ir()
            .store_field(st, alloca.ptr(), idx, v, &labels::ll_struct_init_gep(idx))?;
    }
    cg.ir()
        .load_at(alloca, labels::LL_STRUCT_LOAD)
        .map_err(Into::into)
}
