//! `Local` and `Param` reads.
//!
//! Both dispatch through their respective slot carrier
//! (`LocalSlot` / `ParamSlot`). The `Direct` arm short-circuits
//! before the per-block load cache because the cache only
//! caches alloca-backed loads — Direct slots return their SSA
//! value verbatim with no IR emitted.

use super::ProgramCodegen;
use crate::error::CodegenError;
use crate::hir_codegen::ctx::resolve::ctx_hint;
use crate::hir_codegen::optimization::nonnull_md;
use crate::hir_codegen::slot;
use crate::labels;
use axle_hir::{HirType, LoadAbiAttrs, LocalId, ParamId};
use inkwell::values::BasicValueEnum;

pub(in crate::hir_codegen) fn load_local<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    id: u32,
    ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let slot = cg.resolve_local(LocalId(id), ctx_hint::LOAD)?;
    match slot {
        slot::LocalSlot::Direct(v) => Ok(v),
        slot::LocalSlot::Alloca(ptr) => {
            if let Some(cached) = cg.cached_local_load(id) {
                return Ok(cached);
            }
            let llvm_ty = cg.mcg.type_mapper.map(ty)?;
            let value = cg.ir().load(llvm_ty, ptr, &labels::ll_load_local(id))?;
            // `HeapOwned` / `HeapShared` / `Borrow` / `ArenaRef` locals
            // load a statically non-null pointer. Read the fact off the
            // binding's sema stamp (`hir_analyses::load_abi_attrs`) rather
            // than re-deriving from the type — the field-load path reads
            // `HirFieldExpr.load_attrs` the same way (CONV-001).
            let nonnull = cg
                .current_local(LocalId(id))
                .is_some_and(|l| l.load_nonnull);
            nonnull_md::attach_from_stamp(
                cg.context,
                value,
                LoadAbiAttrs {
                    nonnull,
                    ..Default::default()
                },
            )?;
            cg.record_local_load(id, value);
            cg.drop_pending_local_store(id);
            Ok(value)
        }
    }
}

pub(in crate::hir_codegen) fn load_param<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    id: u32,
    ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let slot = cg.resolve_param(ParamId(id), ctx_hint::LOAD)?;
    let llvm_ty = cg.mcg.type_mapper.map(ty)?;
    slot.read(cg.ir(), llvm_ty, &labels::ll_load_param(id))
}
