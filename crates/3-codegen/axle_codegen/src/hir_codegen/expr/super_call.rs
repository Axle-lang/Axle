//! `super(args)` dispatch inside a derived-class constructor.
//! Resolves the base class via the codegen `class_bases` index, then
//! calls `Base::__ctor(self, args…)`.

use super::args;
use super::ProgramCodegen;
use crate::error::{internal_err, msg, unsupported, CodegenError};
use crate::hir_codegen::ctx::resolve::ctx_hint;
use crate::hir_codegen::read;
use crate::labels;
use axle_hir::{HirSuperCall, ParamId};

/// `super(args)` inside a derived-class constructor.
///
/// Reads the pre-resolved `base_ctor` field off the HIR (sema
/// populates it in `stmt::misc::super_call`).
/// The fall-back lookup against `read::class::base` /
/// `read::class::constructor` covers the diagnostic-only path
/// where sema couldn't resolve (e.g. `super(...)` outside a
/// derived class — already E0001'd).
pub(in crate::hir_codegen) fn lower_super_call<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    sc: &HirSuperCall,
) -> Result<(), CodegenError> {
    let ctor_fid = match sc.base_ctor {
        Some(fid) => fid,
        None => {
            // Sema didn't pre-resolve : either there's no enclosing
            // class / no base / no base ctor. Surface the typed
            // diagnostic for each missing piece.
            let Some(class_id_raw) = cg.state.bindings.current_class else {
                return Err(unsupported(msg::SUPER_OUTSIDE_CLASS));
            };
            let class_id = axle_hir::TypeId::new(class_id_raw);
            let Some(base_id) = read::class::base(cg, class_id) else {
                return Err(unsupported(msg::SUPER_BASE_MISSING));
            };
            let Some(fid) = read::class::constructor(cg, base_id) else {
                return Err(unsupported(msg::super_base_no_ctor(base_id)));
            };
            fid
        }
    };
    let base_ctor = cg.resolve_function(ctor_fid)?;

    // Resolve `self` — the first param of the enclosing function.
    let self_param_id = cg
        .state
        .bindings
        .current_self
        .ok_or_else(|| internal_err(msg::SELF_PARAM_MISSING))?;
    let self_slot = cg.resolve_param(ParamId(self_param_id), ctx_hint::SUPER_CALL_SELF)?;
    let ptr_ty = cg.opaque_ptr_type();
    let self_val = self_slot.read(cg.ir(), ptr_ty.into(), labels::LL_SUPER_SELF)?;

    // Lower the caller-supplied args and prepend `self`. Width
    // matching against the base ctor's LLVM signature is handled
    // upstream by `stmt::misc::super_arg_check` (`wrap_implicit_widening`
    // wraps mismatched numerics with a `HirCast` before this point).
    let lowered = args::lower_args_prepended(cg, self_val, &sc.args, args::ArgProofs::None)?;
    cg.ir().call(base_ctor, &lowered, labels::LL_SUPER_CTOR)?;
    Ok(())
}
