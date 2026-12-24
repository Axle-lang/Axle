//! `HirStmtKind::DropClosureEnv` — release a closure environment at scope exit.
//!
//! Entry: the environment's tier, its ordered field types, and the co-owned
//! field set, all stamped by sema. Exit: every co-owned `Shared<T>` field's
//! strong reference released and the heap buffer freed — or nothing at all for
//! a stack environment, which the frame reclaims.

use axle_hir_core::ty::HirType;

use axle_hir::expr::{EnvTier, OwnedEnvField};
use axle_hir::stmt::ReleasedStorage;

use axle_codegen_llvm_kernel::downcast;
use axle_codegen_llvm_kernel::ir::Pointer;

use super::env_layout::env_struct_type;
use crate::alloc::refcount;
use crate::alloc::tier_resolver;
use crate::error::{internal_err, msg, CodegenError};
use crate::expr::leaves::locals;
use crate::labels;
use crate::ProgramCodegen;

/// Frees a heap-tier closure environment at scope exit, first releasing each
/// co-owned `Shared<T>` field's strong reference. A `Stack` tier is reclaimed
/// with the frame and emits nothing.
pub(crate) fn lower_drop_closure_env<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    storage: ReleasedStorage,
    tier: EnvTier,
    field_tys: &[HirType],
    owned_fields: &[OwnedEnvField],
) -> Result<(), CodegenError> {
    match tier {
        EnvTier::Stack => Ok(()),
        EnvTier::Shared => Err(internal_err(msg::UNSUPPORTED_CLOSURE_SHARED_ENV)),
        EnvTier::Heap => {
            // Only the `env` half of the fat value is heap-allocated.
            let fat_val = match storage {
                ReleasedStorage::Local(local) => locals::load_local(cg, local)?,
                ReleasedStorage::FrameField(index) => {
                    let held = cg.frame_field_addr(index)?;
                    cg.ir().load_at(held, labels::LL_CLOSURE_VALUE)?
                }
            };
            let fat =
                downcast::expect_struct(fat_val, "closure binding holds a fat function value")?;
            let (_code, env) =
                cg.ir()
                    .split_fat_pointer(fat, labels::LL_FNVAL_CODE, labels::LL_FNVAL_ENV)?;
            release_owned_fields(cg, env, field_tys, owned_fields)?;
            tier_resolver::emit_buffer_free(cg, env, None)
        }
    }
}

/// Releases each co-owned `Shared<T>` field of a heap environment with the
/// conditional decrement-and-drop, whose last-strong arm frees the referent.
/// Each dec is matched one-for-one by the inc the capture-time store emitted.
fn release_owned_fields<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    env: Pointer<'ctx>,
    field_tys: &[HirType],
    owned_fields: &[OwnedEnvField],
) -> Result<(), CodegenError> {
    if owned_fields.is_empty() {
        return Ok(());
    }
    let env_st = env_struct_type(cg, field_tys)?;
    for field in owned_fields {
        let field_ptr = cg.ir().struct_gep(
            env_st,
            env,
            field.index,
            &labels::ll_closure_env_gep(field.index),
        )?;
        let shared = cg
            .ir()
            .load_ptr_at(field_ptr, &labels::ll_closure_env_load(field.index))?;
        // No HIR `RefcountDec` node carries this dec; atomicity comes from the
        // field's class, as for the capture-time inc.
        let atomicity = cg.refcount_atomicity(field.class_id);
        // The capture's nullability stamp, not the field type: a zeroed-slot
        // capture keeps its `HeapShared(_)` type.
        refcount::emit_refcount_dec_with_drop(
            cg,
            shared,
            field.class_id,
            atomicity,
            field.nullability,
        )?;
    }
    Ok(())
}
