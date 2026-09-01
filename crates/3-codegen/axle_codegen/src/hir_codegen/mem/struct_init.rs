//! `StructName { field: value, ... }` lowering — alloca-and-populate.

use crate::error::CodegenError;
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
        // Shift past the class `__type_id` header (no-op for structs,
        // which are the usual `Foo { … }` literal target).
        let idx = cg.phys_field_index(ty, f.index);
        // Through the kernel's checked store, which asks the struct what the
        // field holds and refuses a value of another shape. Nothing is adapted
        // here: a value widening into a `T | null` field arrives already
        // wrapped, because `coerce::into_slot` stamps that cast in sema. This
        // is the guard that says so — a bare `T` reaching a tagged
        // `{ i1, T }` field used to be stored raw, landing on the present flag
        // and leaving the value at 0, with nothing red.
        cg.ir()
            .store_field(st, alloca, idx, v, &labels::ll_struct_init_gep(idx))?;
    }
    cg.ir()
        .load(st.as_basic_type_enum(), alloca, labels::LL_STRUCT_LOAD)
        .map_err(Into::into)
}
