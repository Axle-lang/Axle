//! `super(args)` dispatch inside a derived-class constructor: emits the call
//! to `Base::__ctor(self, args…)`, with the base constructor already resolved
//! by sema onto the HIR node.

use axle_hir::{HirSuperCall, ParamId};

use super::{args, ProgramCodegen};
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::ctx::resolve::ctx_hint;
use crate::labels;

/// `super(args)` inside a derived-class constructor.
///
/// Reads the `base_ctor` sema resolved onto the node. `None` is a site sema
/// declined to resolve, which reports its own E0xxx, so it reaching codegen is
/// the two phases disagreeing.
pub(in crate::hir_codegen) fn lower_super_call<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    sc: &HirSuperCall,
) -> Result<(), CodegenError> {
    let Some(ctor_fid) = sc.base_ctor else {
        return Err(internal_err(msg::SUPER_TARGET_UNRESOLVED_LEAKED_PAST_SEMA));
    };
    let base_ctor = cg.resolve_function(ctor_fid)?;

    // Resolve `self` — the first param of the enclosing function.
    let self_param_id = cg
        .state
        .bindings
        .current_self
        .ok_or_else(|| internal_err(msg::SELF_PARAM_MISSING))?;
    let self_slot = cg.resolve_param(ParamId(self_param_id), ctx_hint::SUPER_CALL_SELF)?;
    let self_val = self_slot.read(cg.ir(), labels::LL_SUPER_SELF)?;

    // Width matching against the base ctor's signature is sema's:
    // `super_arg_check` wraps mismatched numerics in a `HirCast`.
    let lowered = args::lower_args_prepended(cg, self_val, &sc.args, args::ArgProofs::None)?;
    cg.ir().call(base_ctor, &lowered, labels::LL_SUPER_CTOR)?;
    Ok(())
}
