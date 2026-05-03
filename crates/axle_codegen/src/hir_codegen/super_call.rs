//! `super(args)` dispatch inside a derived-class constructor.
//! Resolves the base class via the codegen `class_bases` index, then
//! calls `Base::__ctor(self, args…)`.

use super::ProgramCodegen;
use crate::error::{internal_err, msg, unsupported, CodegenError};
use crate::labels;
use axle_hir::HirExpr;

/// `super(args)` inside a derived-class constructor. Resolves the
/// base class via `cg.indices.class_bases[cg.state.current_class]`, then
/// calls `Base::__ctor(self, args…)`.
pub(super) fn super_call<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    args: &[HirExpr],
) -> Result<(), CodegenError> {
    let Some(class_id_raw) = cg.state.current_class else {
        return Err(unsupported(
            "super(...) outside of a class method (no enclosing class)",
        ));
    };
    let class_id = axle_hir::TypeId::new(class_id_raw);
    let Some(&Some(base_id)) = cg.indices.class_bases.get(&class_id) else {
        return Err(unsupported("super(...) in a class with no base"));
    };
    let Some(&ctor_fid) = cg.indices.constructors.get(&base_id) else {
        return Err(unsupported(msg::super_base_no_ctor(base_id.0)));
    };
    let base_ctor = cg.mcg.functions[ctor_fid.0 as usize];

    // Resolve `self` — the first param of the enclosing function.
    let self_param_id = cg
        .state
        .current_this
        .ok_or_else(|| internal_err(msg::SELF_PARAM_MISSING))?;
    let self_slot = cg
        .state
        .params
        .get(&self_param_id)
        .ok_or_else(|| internal_err(msg::super_self_not_bound(self_param_id)))?;
    let ptr_ty = cg.opaque_ptr_type();
    let self_val = self_slot.read(&cg.mcg.builder, ptr_ty.into(), labels::LL_SUPER_SELF)?;

    // Lower the caller-supplied args and prepend `self`.
    let lowered = cg.lower_args_prepended(self_val, args)?;
    cg.mcg
        .builder
        .build_call(base_ctor, &lowered, labels::LL_SUPER_CTOR)?;
    Ok(())
}
