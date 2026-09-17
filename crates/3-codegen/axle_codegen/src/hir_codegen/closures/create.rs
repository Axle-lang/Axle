//! `HirExprKind::Closure` — build the environment in the creating frame and
//! assemble the fat `{ code, env }` value.
//!
//! Entry: a `HirClosure` whose capture set, per-field type, storage tier and
//! per-capture refcount duty are already stamped. Exit: a fat pointer value,
//! with the environment fully initialised and every co-owned `Shared<T>`
//! capture's strong count bumped.

use axle_hir::{CaptureSource, EnvTier, HirClosure};

use axle_codegen_kernel::downcast;
use axle_codegen_kernel::ir::Value;

use super::env_layout::env_struct_type;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::alloc::refcount::{self, PointerNullability};
use crate::hir_codegen::expr::leaves::locals;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;

/// Lower `HirExprKind::Closure` into the fat `{ code, env }` value.
pub(in crate::hir_codegen) fn lower_closure<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    closure: &HirClosure,
) -> Result<Value<'ctx>, CodegenError> {
    // The hoisted body already carries the closure ABI (`closure_env` is
    // `Some`), so its `FunctionValue` is the code pointer directly.
    let code = cg.resolve_function(closure.fid)?.address();

    let field_tys: Vec<_> = closure.captures.iter().map(|c| c.ty.clone()).collect();
    let env_st = env_struct_type(cg, &field_tys)?;

    // Allocate the environment in the tier sema stamped.
    let env_ptr = match closure.env_tier {
        EnvTier::Heap => cg.emit_struct_malloc(env_st)?,
        // The entry alloca dies with the creating frame, so this tier is sound
        // only where the closure value cannot outlive it. The escape stamp that
        // is the whole guarantee is stated in `closures`' module docs.
        EnvTier::Stack => cg.entry_slot(env_st.into(), labels::LL_CLOSURE_ENV)?.ptr(),
        // Stage 1 never stamps `Shared` — a refcounted environment is a
        // later stage. Fail loudly rather than emit a wrong-tier alloc.
        EnvTier::Shared => return Err(internal_err(msg::UNSUPPORTED_CLOSURE_SHARED_ENV)),
    };

    // Store each capture (read in this — the creating — frame) into its
    // environment field, in capture order.
    for (i, capture) in closure.captures.iter().enumerate() {
        let value = read_capture_source(cg, &capture.source)?;
        let field_ptr = cg.ir().struct_gep(
            env_st,
            env_ptr,
            i as u32,
            &labels::ll_closure_env_gep(i as u32),
        )?;
        cg.ir().store_at(field_ptr, value)?;
        // A `Shared<T>` captured into an escaping environment is co-owned:
        // the environment holds an independent strong reference, so bump the
        // count now. Sema stamps `refcount_on_capture` (only for a heap tier
        // and a `Shared` field); codegen transcribes the inc, matched by the
        // `DropClosureEnv` teardown's per-field dec. A scalar copy and a
        // borrowing (stack-tier) capture leave the flag unset.
        //
        // The inc trails the store, which is sound because
        // [`read_capture_source`] emits a `Local` or `Param` load and nothing
        // in between can release the referent. A capture source able to run
        // user code would have to take the inc ahead of the store.
        if capture.refcount_on_capture {
            let shared_ptr = downcast::expect_ptr(value, "a co-owned Shared capture is a pointer")?;
            // No HIR `RefcountInc` node carries this capture-time inc (it
            // rides the closure environment's field-store instead) —
            // resolve atomicity from the captured class at this call site.
            let atomicity = cg.refcount_atomicity(capture.ty.peel_class_id());
            // `refcount_on_capture` is stamped only for a capture typed
            // exactly `HeapShared(_)` (never `Nullable`, see
            // `escape::promoter::StackPromoter`), so its static type always
            // proves non-null here too.
            let nullability = PointerNullability::of_direct_type(&capture.ty);
            refcount::emit_refcount_inc_ptr(cg, atomicity, shared_ptr, nullability)?;
        }
    }

    let fat = cg
        .ir()
        .build_fat_pointer(code, env_ptr, labels::LL_CLOSURE_VALUE)?;
    Ok(fat.into())
}

/// Read a captured binding in the creating frame — a `Local` or a `Param`
/// load. `self` capture is rejected in sema (E0700), so it never reaches
/// codegen; surface an internal error if it somehow does.
fn read_capture_source<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    source: &CaptureSource,
) -> Result<Value<'ctx>, CodegenError> {
    match source {
        CaptureSource::Local(id) => locals::load_local(cg, id.0),
        CaptureSource::Param(id) => locals::load_param(cg, id.0),
        CaptureSource::SelfRecv => Err(internal_err(msg::ENV_CAPTURE_OUTSIDE_CLOSURE)),
    }
}
