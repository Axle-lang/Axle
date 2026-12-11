//! The closure environment's LLVM struct type — derived in one place for both
//! sides of the store/load pair.
//!
//! Entry: the ordered capture field types sema stamped (`HirClosure::captures`
//! on the creating side, `HirFunction::closure_env` inside a hoisted body).
//! Exit: an interned `StructRepr`. Every store site and every load site comes
//! through here, so the two agree by identity rather than by two derivations
//! that happen to match.

use axle_hir::HirType;

use axle_codegen_llvm_kernel::types::{Packing, StructRepr};

use crate::error::CodegenError;
use crate::hir_codegen::ProgramCodegen;

/// The anonymous LLVM struct type of a closure environment: field `i` is the
/// ABI type of the `i`-th capture. LLVM interns structural types, so the store
/// side and the load side hold the same type by identity.
pub(super) fn env_struct_type<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    field_tys: &[HirType],
) -> Result<StructRepr<'ctx>, CodegenError> {
    let mut fields = Vec::with_capacity(field_tys.len());
    for t in field_tys {
        fields.push(cg.mcg.type_mapper.map(t)?);
    }
    Ok(cg.types().struct_of(&fields, Packing::Padded))
}
