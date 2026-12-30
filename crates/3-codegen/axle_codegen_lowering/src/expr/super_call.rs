//! `super(args)` dispatch inside a derived-class constructor: emits the call
//! to `Base::__ctor(self, args…)`, with the base constructor already resolved
//! by sema onto the HIR node.

use axle_hir::stmt::HirSuperCall;

use super::{args, ProgramCodegen};
use crate::ctx::resolve::ctx_hint;
use crate::error::{internal_err, msg, CodegenError};
use crate::exceptions;
use crate::labels;

/// `super(args)` inside a derived-class constructor.
///
/// Reads the `base_ctor` sema resolved onto the node. `None` is a site sema
/// declined to resolve, which reports its own E0xxx, so it reaching codegen is
/// the two phases disagreeing.
///
/// A base constructor that throws leaves its object unbuilt, so the rest of this
/// constructor does not run: the check is the one a `new` makes after its constructor.
pub(crate) fn lower_super_call<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    sc: &HirSuperCall,
) -> Result<(), CodegenError> {
    let Some(ctor_fid) = sc.base_ctor else {
        return Err(internal_err(msg::SUPER_TARGET_UNRESOLVED_LEAKED_PAST_SEMA));
    };
    let base_ctor = cg.resolve_function(ctor_fid)?;

    let self_param_id = cg
        .state
        .bindings
        .current_self
        .ok_or_else(|| internal_err(msg::SELF_PARAM_MISSING))?;
    let self_slot = cg.resolve_param(self_param_id, ctx_hint::SUPER_CALL_SELF)?;
    let self_val = self_slot.read(cg.ir(), labels::LL_SUPER_SELF)?;

    // Sema's `super_arg_check` wraps width-mismatched numerics in a `HirCast`.
    let lowered = args::lower_args_prepended(cg, self_val, &sc.args, args::ArgProofs::NoCarrier)?;
    cg.ir().call(base_ctor, &lowered, labels::LL_SUPER_CTOR)?;
    if cg.callee_may_throw(ctor_fid) {
        exceptions::emit_polled_unwind_check(cg, sc.unwind.replay())?;
    }
    Ok(())
}
