//! `Local` and `Param` reads.
//!
//! Both dispatch through their respective slot carrier
//! (`LocalSlot` / `ParamSlot`). The `Direct` arm short-circuits
//! before the per-block load cache because the cache only
//! caches alloca-backed loads — Direct slots return their SSA
//! value verbatim with no IR emitted.

use super::super::super::slot;
use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use axle_hir::HirType;
use inkwell::values::BasicValueEnum;

pub(in crate::hir_codegen) fn load_local<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    id: u32,
    ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let slot = *cg
        .state
        .locals
        .get(&id)
        .ok_or_else(|| internal_err(msg::local_not_bound("load", id)))?;
    match slot {
        slot::LocalSlot::Direct(v) => Ok(v),
        slot::LocalSlot::Alloca(ptr) => {
            if let Some(cached) = cg.cached_local_load(id) {
                return Ok(cached);
            }
            let llvm_ty = cg.mcg.type_mapper.map(ty)?;
            let value = cg
                .mcg
                .builder
                .build_load(llvm_ty, ptr, &labels::ll_load_local(id))?;
            cg.record_local_load(id, value);
            Ok(value)
        }
    }
}

pub(in crate::hir_codegen) fn load_param<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    id: u32,
    ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let slot = cg
        .state
        .params
        .get(&id)
        .ok_or_else(|| internal_err(msg::param_not_bound("load", id)))?;
    let llvm_ty = cg.mcg.type_mapper.map(ty)?;
    slot.read(&cg.mcg.builder, llvm_ty, &labels::ll_load_param(id))
}
