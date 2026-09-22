//! `HirExprKind::EnvCapture(i)` — read capture `i` inside a hoisted body.
//!
//! Entry: the builder positioned in a function whose `closure_env` layout is
//! stamped. Exit: the capture's value, loaded at the type the environment's own
//! layout gives the field.

use axle_codegen_kernel::ir::Value;
use axle_codegen_kernel::{calls, downcast};

use super::env_layout::env_struct_type;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::{read, ProgramCodegen};
use crate::labels;

/// Lower `HirExprKind::EnvCapture(i)` — read the `i`-th capture out of the
/// current hoisted body's environment (the trailing `ptr env` parameter).
///
/// The value is read at the type the environment's own layout gives the
/// field, not at the capture expression's type: the layout is what the
/// creating frame stored through, and a second derivation of the same fact is
/// a second chance to disagree with it.
pub(in crate::hir_codegen) fn lower_env_capture<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    index: u32,
) -> Result<Value<'ctx>, CodegenError> {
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
    // The closure ABI appends the environment *after* the parameters the
    // signature actually carries, and `read::function::abi_params` is the single
    // answer to which those are — the same one the declaration and the body's
    // parameter binding build from. Counting `f.params` instead would include a
    // receiver the signature drops (`SelfAbiKind::SynthesizedNotPassed`) and
    // name a slot one past the end of the signature on exactly that shape.
    let env_slot = read::function::abi_params(f).len();
    let env_st = env_struct_type(cg, &layout.field_tys)?;

    let llvm_fn = cg.current_function()?;
    let env_ptr = downcast::expect_ptr(
        calls::nth_param(llvm_fn, env_slot)?,
        "closure environment is the trailing pointer parameter",
    )?;

    let field_ptr =
        cg.ir()
            .struct_gep(env_st, env_ptr, index, &labels::ll_closure_env_gep(index))?;
    Ok(cg
        .ir()
        .load_at(field_ptr, &labels::ll_closure_env_load(index))?)
}
