//! `Local` and `Param` reads.
//!
//! Both dispatch through their slot carrier (`LocalSlot` / `ParamSlot`). A
//! `Direct` slot returns its SSA value with no IR, ahead of the per-block load
//! cache, which only caches alloca-backed loads.

use axle_hir_core::ids::{LocalId, ParamId};
use axle_hir_core::verdict::LoadAbiAttrs;

use axle_codegen_llvm_kernel::ir::Value;

use super::ProgramCodegen;
use crate::ctx::resolve::ctx_hint;
use crate::error::CodegenError;
use crate::labels;
use crate::optimization::nonnull_md;
use crate::{read, slot};

/// Reads a local: its SSA value when `Direct`, else the cached load of this
/// block or a fresh `load` carrying the `!nonnull` sema stamped.
pub(crate) fn load_local<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    id: LocalId,
) -> Result<Value<'ctx>, CodegenError> {
    let slot = cg.resolve_local(id, ctx_hint::LOAD)?;
    match slot {
        slot::LocalSlot::Direct(v) => Ok(v),
        slot::LocalSlot::Alloca(addr) => {
            if let Some(cached) = cg.cached_local_load(id) {
                return Ok(cached);
            }
            let value = cg.ir().load_at(addr, &labels::ll_load_local(id))?;
            let nonnull = read::local::load_is_nonnull(cg, id);
            nonnull_md::attach_from_stamp(
                cg.md(),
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

/// Reads a parameter through its slot.
///
/// The slot of a value that crossed as an address is its storage
/// (`functions::bind_params`), so the read loads the whole value: what a `return`,
/// a `let` or a field store consumes. The places that want the address (an index
/// receiver, an array argument) resolve the slot themselves and never come here.
pub(crate) fn load_param<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    id: ParamId,
) -> Result<Value<'ctx>, CodegenError> {
    let slot = cg.resolve_param(id, ctx_hint::LOAD)?;
    slot.read(cg.ir(), &labels::ll_load_param(id))
}
