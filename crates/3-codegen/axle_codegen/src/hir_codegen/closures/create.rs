//! `HirExprKind::Closure` — build the environment in the creating frame and
//! assemble the fat `{ code, env }` value.
//!
//! Entry: a `HirClosure` whose capture set, per-field type, storage tier and
//! per-capture refcount duty are already stamped. Exit: a fat pointer value,
//! with the environment fully initialised and every co-owned `Shared<T>`
//! capture's strong count bumped.

use axle_hir::{CaptureSource, EnvTier, HirClosure};

use axle_codegen_llvm_kernel::downcast;
use axle_codegen_llvm_kernel::ir::Value;

use super::env_layout::env_struct_type;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::alloc::refcount;
use crate::hir_codegen::expr::leaves::locals;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;

/// Lowers `HirExprKind::Closure` into the fat `{ code, env }` value.
pub(in crate::hir_codegen) fn lower_closure<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    closure: &HirClosure,
) -> Result<Value<'ctx>, CodegenError> {
    // The hoisted body already carries the closure ABI, so its address is the
    // code pointer.
    let code = cg.resolve_function(closure.fid)?.address();

    let field_tys: Vec<_> = closure.captures.iter().map(|c| c.ty.clone()).collect();
    let env_st = env_struct_type(cg, &field_tys)?;

    let env_ptr = match closure.env_tier {
        EnvTier::Heap => cg.emit_struct_malloc(env_st)?,
        // Sound only where the closure cannot outlive the creating frame; the
        // escape stamp is the whole guarantee (see the `closures` module docs).
        EnvTier::Stack => cg.entry_slot(env_st.into(), labels::LL_CLOSURE_ENV)?.ptr(),
        // Sema stamps only `Stack` or `Heap`.
        EnvTier::Shared => return Err(internal_err(msg::UNSUPPORTED_CLOSURE_SHARED_ENV)),
    };

    // Captures are read in the creating frame and stored in capture order.
    for (i, capture) in closure.captures.iter().enumerate() {
        let value = read_capture_source(cg, &capture.source)?;
        let field_ptr = cg.ir().struct_gep(
            env_st,
            env_ptr,
            i as u32,
            &labels::ll_closure_env_gep(i as u32),
        )?;
        cg.ir().store_at(field_ptr, value)?;
        // A `Shared<T>` captured into a heap environment is co-owned: the
        // environment holds its own strong reference (sema's
        // `refcount_on_capture`), released by the `DropClosureEnv` walk. The inc
        // trails the store because `read_capture_source` is a plain load that
        // cannot release the referent; a source able to run user code would need
        // the inc first.
        if capture.refcount_on_capture {
            let shared_ptr = downcast::expect_ptr(value, "a co-owned Shared capture is a pointer")?;
            // No HIR `RefcountInc` node carries this inc, so atomicity comes
            // from the captured class. Nullability is sema's stamp: the type
            // cannot answer, since a zeroed-slot capture keeps its `HeapShared(_)` type.
            let atomicity = cg.refcount_atomicity(capture.ty.peel_class_id());
            refcount::emit_refcount_inc_ptr(cg, atomicity, shared_ptr, capture.nullability)?;
        }
    }

    let fat = cg
        .ir()
        .build_fat_pointer(code, env_ptr, labels::LL_CLOSURE_VALUE)?;
    Ok(fat.into())
}

/// Loads a captured `Local` or `Param` in the creating frame. Capturing `self` is
/// rejected in sema (E0700), so it is an internal error here.
fn read_capture_source<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    source: &CaptureSource,
) -> Result<Value<'ctx>, CodegenError> {
    match source {
        CaptureSource::Local(id) => locals::load_local(cg, *id),
        CaptureSource::Param(id) => locals::load_param(cg, *id),
        CaptureSource::SelfRecv => Err(internal_err(msg::ENV_CAPTURE_OUTSIDE_CLOSURE)),
    }
}
