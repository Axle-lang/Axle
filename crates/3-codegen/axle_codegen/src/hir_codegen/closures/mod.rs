//! Capturing-closure lowering — `HirExprKind::Closure`,
//! `HirExprKind::EnvCapture`, and `HirStmtKind::DropClosureEnv`.
//!
//! A capturing lambda value is the uniform fat pointer `{ ptr code, ptr
//! env }` (the same representation as a bare [`HirExprKind::FnValue`]),
//! except its `env` half points at a heap or stack **environment** struct
//! holding the captured bindings. Sema stamps every shape decision — the
//! capture set, each field type, and the storage tier — so this module
//! only transcribes it:
//!
//! * [`lower_closure`] builds the environment in the *creating* frame
//!   (each capture read there), stores the captures into it, and assembles
//!   the fat value with the hoisted function's code pointer (which already
//!   carries the trailing-`ptr env` closure ABI).
//! * [`lower_env_capture`] runs inside a hoisted body: the environment is
//!   the trailing LLVM parameter, so it GEPs field `i` and loads it.
//! * [`lower_drop_closure_env`] frees a heap environment at scope exit.
//!
//! The environment struct type is derived identically on both sides —
//! from the ordered capture field types — so LLVM interns one anonymous
//! struct and the store side and the load side agree by identity.

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::read;
use crate::labels;
use axle_codegen_kernel::{expect_ptr, expect_struct};
use axle_hir::{CaptureSource, EnvTier, HirClosure, HirType, LocalId};
use inkwell::types::{BasicType, StructType};
use inkwell::values::BasicValueEnum;

/// Lower `HirExprKind::Closure` into the fat `{ code, env }` value.
pub(in crate::hir_codegen) fn lower_closure<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    closure: &HirClosure,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    // The hoisted body already carries the closure ABI (`closure_env` is
    // `Some`), so its `FunctionValue` is the code pointer directly.
    let code = cg
        .resolve_function(closure.fid)?
        .as_global_value()
        .as_pointer_value();

    let field_tys: Vec<HirType> = closure.captures.iter().map(|c| c.ty.clone()).collect();
    let env_st = env_struct_type(cg, &field_tys)?;

    // Allocate the environment in the tier sema stamped.
    let env_ptr = match closure.env_tier {
        EnvTier::Heap => cg.emit_struct_malloc(env_st)?,
        EnvTier::Stack => {
            cg.build_entry_alloca(env_st.as_basic_type_enum(), labels::LL_CLOSURE_ENV)?
        }
        // Stage 1 never stamps `Shared` — a refcounted environment is a
        // later stage. Fail loudly rather than emit a wrong-tier alloc.
        EnvTier::Shared => return Err(internal_err(msg::UNSUPPORTED_CLOSURE_SHARED_ENV)),
    };

    // Store each capture (read in this — the creating — frame) into its
    // environment field, in capture order.
    for (i, capture) in closure.captures.iter().enumerate() {
        let value = read_capture_source(cg, &capture.source, &capture.ty)?;
        let field_ptr = cg.ir().struct_gep(
            env_st,
            env_ptr,
            i as u32,
            &labels::ll_closure_env_gep(i as u32),
        )?;
        cg.ir().store(field_ptr, value)?;
        // A `Shared<T>` captured into an escaping environment is co-owned:
        // the environment holds an independent strong reference, so bump the
        // count now. Sema stamps `refcount_on_capture` (only for a heap tier
        // and a `Shared` field); codegen transcribes the inc, matched by the
        // `DropClosureEnv` teardown's per-field dec. A scalar copy and a
        // borrowing (stack-tier) capture leave the flag unset.
        if capture.refcount_on_capture {
            let shared_ptr = expect_ptr(value, "a co-owned Shared capture is a pointer")?;
            // No HIR `RefcountInc` node carries this capture-time inc (it
            // rides the closure environment's field-store instead) —
            // resolve atomicity from the captured class at this call site.
            let atomicity = cg.refcount_atomicity(capture.ty.peel_class_id());
            // `refcount_on_capture` is stamped only for a capture typed
            // exactly `HeapShared(_)` (never `Nullable`, see
            // `escape::promoter::StackPromoter`), so its static type always
            // proves non-null here too.
            let nullability =
                crate::hir_codegen::alloc::refcount::PointerNullability::of_direct_type(
                    &capture.ty,
                );
            crate::hir_codegen::alloc::refcount::emit_refcount_inc_ptr(
                cg,
                atomicity,
                shared_ptr,
                nullability,
            )?;
        }
    }

    let fat = cg
        .ir()
        .build_fat_pointer(code, env_ptr, labels::LL_CLOSURE_VALUE)?;
    Ok(fat.into())
}

/// Lower `HirExprKind::EnvCapture(i)` — read the `i`-th capture out of the
/// current hoisted body's environment (the trailing `ptr env` parameter).
pub(in crate::hir_codegen) fn lower_env_capture<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    index: u32,
    result_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    // The environment struct type is derived from the current function's
    // stamped `closure_env` layout — identical to the one the creating
    // frame built the environment with.
    let fid = cg
        .state
        .bindings
        .current_fn_id
        .ok_or_else(|| internal_err(msg::ENV_CAPTURE_OUTSIDE_CLOSURE))?;
    let f = read::function::definition(cg, fid)
        .ok_or_else(|| internal_err(msg::ENV_CAPTURE_OUTSIDE_CLOSURE))?;
    let layout = f
        .closure_env
        .as_ref()
        .ok_or_else(|| internal_err(msg::ENV_CAPTURE_OUTSIDE_CLOSURE))?;
    // The env is the trailing LLVM parameter — the user params keep slots
    // `0..n`, so its slot is `f.params.len()`.
    let env_slot = f.params.len() as u32;
    let field_tys = layout.field_tys.clone();
    let env_st = env_struct_type(cg, &field_tys)?;

    let llvm_fn = cg.current_function()?;
    let env_ptr = expect_ptr(
        llvm_fn
            .get_nth_param(env_slot)
            .ok_or_else(|| internal_err(msg::param_index_missing(env_slot as usize)))?,
        "closure environment is the trailing pointer parameter",
    )?;

    let field_ptr =
        cg.ir()
            .struct_gep(env_st, env_ptr, index, &labels::ll_closure_env_gep(index))?;
    let field_ty = cg.mcg.type_mapper.map(result_ty)?;
    Ok(cg
        .ir()
        .load(field_ty, field_ptr, &labels::ll_closure_env_load(index))?)
}

/// Lower `HirStmtKind::DropClosureEnv` — free a heap-tier closure
/// environment at scope exit, first releasing each co-owned `Shared<T>`
/// field's strong reference. A `Stack` tier is reclaimed with the frame,
/// so it emits nothing.
pub(in crate::hir_codegen) fn lower_drop_closure_env<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    env_local: LocalId,
    tier: EnvTier,
    field_tys: &[HirType],
    owned_fields: &[axle_hir::OwnedEnvField],
) -> Result<(), CodegenError> {
    match tier {
        // A stack environment lives in the frame's entry alloca — nothing
        // to release.
        EnvTier::Stack => Ok(()),
        EnvTier::Shared => Err(internal_err(msg::UNSUPPORTED_CLOSURE_SHARED_ENV)),
        EnvTier::Heap => {
            // Load the closure's fat value from the binding, split off the
            // `env` half, and free that single heap allocation.
            let local_ty = cg
                .current_local(env_local)
                .map(|l| l.ty.clone())
                .ok_or_else(|| internal_err(msg::ENV_CAPTURE_OUTSIDE_CLOSURE))?;
            let fat_val = super::expr::leaves::locals::load_local(cg, env_local.0, &local_ty)?;
            let fat = expect_struct(fat_val, "closure binding holds a fat function value")?;
            let (_code, env) =
                cg.ir()
                    .split_fat_pointer(fat, labels::LL_FNVAL_CODE, labels::LL_FNVAL_ENV)?;
            // Release each co-owned `Shared<T>` field before freeing the
            // buffer: load the captured pointer and run the conditional
            // decrement-and-drop (the last-strong ref frees the referent).
            // Sema stamps `owned_fields`, so codegen never re-derives which
            // fields carry a refcount (CONV-001). Matched one-for-one by the
            // `RefcountInc` emitted at capture time.
            if !owned_fields.is_empty() {
                let env_st = env_struct_type(cg, field_tys)?;
                for field in owned_fields {
                    let field_ty = field_tys
                        .get(field.index as usize)
                        .ok_or_else(|| internal_err(msg::ENV_CAPTURE_OUTSIDE_CLOSURE))?;
                    let llvm_field_ty = cg.mcg.type_mapper.map(field_ty)?;
                    let field_ptr = cg.ir().struct_gep(
                        env_st,
                        env,
                        field.index,
                        &labels::ll_closure_env_gep(field.index),
                    )?;
                    let shared = expect_ptr(
                        cg.ir().load(
                            llvm_field_ty,
                            field_ptr,
                            &labels::ll_closure_env_load(field.index),
                        )?,
                        "a co-owned Shared env field holds a pointer",
                    )?;
                    // No HIR `RefcountDec` node carries this env-teardown
                    // dec either — resolve atomicity from the field's
                    // class at this call site, same as the capture-time inc.
                    let atomicity = cg.refcount_atomicity(field.class_id);
                    // Only a capture stamped `refcount_on_capture` — always
                    // typed exactly `HeapShared(_)`, never `Nullable` — ends
                    // up in `owned_fields` (see `drop_insertion::closure_env_drop`),
                    // so this field's static type always proves non-null.
                    let nullability =
                        crate::hir_codegen::alloc::refcount::PointerNullability::of_direct_type(
                            field_ty,
                        );
                    crate::hir_codegen::alloc::refcount::emit_refcount_dec_with_drop(
                        cg,
                        shared,
                        field.class_id,
                        atomicity,
                        nullability,
                    )?;
                }
            }
            crate::hir_codegen::alloc::tier_resolver::emit_buffer_free(cg, env, None)
        }
    }
}

/// The anonymous LLVM struct type of a closure environment: field `i` is
/// the ABI type of the `i`-th capture. The single builder both the store
/// side ([`lower_closure`]) and the load side ([`lower_env_capture`]) use,
/// so LLVM interns one type and they agree by identity.
fn env_struct_type<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    field_tys: &[HirType],
) -> Result<StructType<'ctx>, CodegenError> {
    let mut fields = Vec::with_capacity(field_tys.len());
    for t in field_tys {
        fields.push(cg.mcg.type_mapper.map(t)?);
    }
    Ok(cg.context.struct_type(&fields, false))
}

/// Read a captured binding in the creating frame — a `Local` or a `Param`
/// load. `self` capture is rejected in sema (E0700), so it never reaches
/// codegen; surface an internal error if it somehow does.
fn read_capture_source<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    source: &CaptureSource,
    ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    match source {
        CaptureSource::Local(id) => super::expr::leaves::locals::load_local(cg, id.0, ty),
        CaptureSource::Param(id) => super::expr::leaves::locals::load_param(cg, id.0, ty),
        CaptureSource::SelfRecv => Err(internal_err(msg::ENV_CAPTURE_OUTSIDE_CLOSURE)),
    }
}
