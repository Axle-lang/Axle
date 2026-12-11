//! `Local` and `Param` reads.
//!
//! Both dispatch through their slot carrier (`LocalSlot` / `ParamSlot`). A
//! `Direct` slot returns its SSA value with no IR, ahead of the per-block load
//! cache, which only caches alloca-backed loads.

use axle_hir::{LoadAbiAttrs, LocalId, ParamId};

use axle_codegen_llvm_kernel::downcast;
use axle_codegen_llvm_kernel::ir::Value;

use super::ProgramCodegen;
use crate::error::{msg, CodegenError};
use crate::hir_codegen::ctx::resolve::ctx_hint;
use crate::hir_codegen::optimization::nonnull_md;
use crate::hir_codegen::read;
use crate::hir_codegen::slot;
use crate::labels;

/// Reads a local: its SSA value when `Direct`, else the cached load of this
/// block or a fresh `load` carrying the `!nonnull` sema stamped.
pub(in crate::hir_codegen) fn load_local<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    id: LocalId,
) -> Result<Value<'ctx>, CodegenError> {
    let slot = cg.resolve_local(id, ctx_hint::LOAD)?;
    match slot {
        slot::LocalSlot::Direct(v) => Ok(v),
        slot::LocalSlot::Alloca(addr) => {
            if let Some(cached) = cg.cached_local_load(id.0) {
                return Ok(cached);
            }
            let value = cg.ir().load_at(addr, &labels::ll_load_local(id.0))?;
            let nonnull = read::local::load_is_nonnull(cg, id);
            nonnull_md::attach_from_stamp(
                cg.md(),
                value,
                LoadAbiAttrs {
                    nonnull,
                    ..Default::default()
                },
            )?;
            cg.record_local_load(id.0, value);
            cg.drop_pending_local_store(id.0);
            Ok(value)
        }
    }
}

/// Reads a parameter through its slot.
///
/// A static `T[N]` crosses the ABI as a pointer to its storage, but the
/// expression that names it is the array *value* (a `return`, a `let`, a field
/// store, a launch argument all consume the aggregate, exactly as a local of the
/// same type reads). The pointer the slot holds is therefore loaded through.
/// The places that want the address (an index receiver, an array argument)
/// resolve the slot themselves and never come here.
pub(in crate::hir_codegen) fn load_param<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    id: ParamId,
) -> Result<Value<'ctx>, CodegenError> {
    let slot = cg.resolve_param(id, ctx_hint::LOAD)?;
    let pointer = slot.read(cg.ir(), &labels::ll_load_param(id.0))?;
    let Some(array_ty) = cg
        .current_param(id)
        .map(read::parameter::ty)
        .filter(|ty| ty.is_static_array())
    else {
        return Ok(pointer);
    };
    let storage = downcast::expect_ptr(pointer, msg::STATIC_ARRAY_PARAM_SLOT_HOLDS_A_POINTER)?;
    let repr = cg.mcg.type_mapper.map(array_ty)?;
    Ok(cg
        .ir()
        .load(repr, storage, labels::LL_ARRAY_PARAM_VALUE_LOAD)?)
}
