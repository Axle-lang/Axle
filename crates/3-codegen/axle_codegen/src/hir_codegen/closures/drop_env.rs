//! `HirStmtKind::DropClosureEnv` — release a closure environment at scope exit.
//!
//! Entry: the environment's tier, its ordered field types, and the co-owned
//! field set, all stamped by sema. Exit: every co-owned `Shared<T>` field's
//! strong reference released and the heap buffer freed — or nothing at all for
//! a stack environment, which the frame reclaims.

use axle_hir::{EnvTier, HirType, LocalId, OwnedEnvField};

use axle_codegen_kernel::downcast;
use axle_codegen_kernel::ir::Pointer;

use super::env_layout::env_struct_type;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::alloc::refcount::{self, PointerNullability};
use crate::hir_codegen::alloc::tier_resolver;
use crate::hir_codegen::expr::leaves::locals;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;

/// Lower `HirStmtKind::DropClosureEnv` — free a heap-tier closure
/// environment at scope exit, first releasing each co-owned `Shared<T>`
/// field's strong reference. A `Stack` tier is reclaimed with the frame,
/// so it emits nothing.
pub(in crate::hir_codegen) fn lower_drop_closure_env<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    env_local: LocalId,
    tier: EnvTier,
    field_tys: &[HirType],
    owned_fields: &[OwnedEnvField],
) -> Result<(), CodegenError> {
    match tier {
        // A stack environment lives in the frame's entry alloca — nothing
        // to release.
        EnvTier::Stack => Ok(()),
        EnvTier::Shared => Err(internal_err(msg::UNSUPPORTED_CLOSURE_SHARED_ENV)),
        EnvTier::Heap => {
            // Load the closure's fat value from the binding, split off the
            // `env` half, and free that single heap allocation.
            let fat_val = locals::load_local(cg, env_local.0)?;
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

/// Release each co-owned `Shared<T>` field of a heap environment: load the
/// captured pointer and run the conditional decrement-and-drop, whose
/// last-strong arm frees the referent.
///
/// Sema stamps `owned_fields`, so codegen never re-derives which fields carry
/// a refcount (CONV-001). Each dec here is matched one-for-one by the inc the
/// capture-time field store emitted.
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
        let field_ty = field_tys
            .get(field.index as usize)
            .ok_or_else(|| internal_err(msg::ENV_CAPTURE_OUTSIDE_CLOSURE))?;
        let field_ptr = cg.ir().struct_gep(
            env_st,
            env,
            field.index,
            &labels::ll_closure_env_gep(field.index),
        )?;
        let shared = cg
            .ir()
            .load_ptr_at(field_ptr, &labels::ll_closure_env_load(field.index))?;
        // No HIR `RefcountDec` node carries this env-teardown dec — resolve
        // atomicity from the field's class at this call site, same as the
        // capture-time inc.
        let atomicity = cg.refcount_atomicity(field.class_id);
        // Only a capture stamped `refcount_on_capture` — always typed exactly
        // `HeapShared(_)`, never `Nullable` — ends up in `owned_fields` (see
        // `drop_insertion::closure_env_drop`), so this field's static type
        // always proves non-null.
        let nullability = PointerNullability::of_direct_type(field_ty);
        refcount::emit_refcount_dec_with_drop(cg, shared, field.class_id, atomicity, nullability)?;
    }
    Ok(())
}
