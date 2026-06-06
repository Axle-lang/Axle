//! `noalias` on Owned parameters — stamped only when provably unique.
//!
//! `noalias` on a parameter promises LLVM that memory reached through
//! it does not alias any *other* pointer the function accesses. The
//! sibling `param_attrs::annotated::apply` emits it for an explicit
//! user `@noalias` (the author takes responsibility). This module adds
//! the *structural* stamp for `own<T>` pointers — but only when it is
//! sound.
//!
//! It is **not** sound to stamp every `own<T>` pointer: Axle does not
//! reject mutable aliasing, so a caller can hand two parameters the
//! same pointer (`let b = a; f(a, b)` — `a` and `b` alias the one
//! buffer). With both stamped `noalias`, LLVM may reorder/merge on a
//! false non-aliasing assumption → miscompile (audit T-2 /
//! soundness-002).
//!
//! Sufficient proof of uniqueness, taken here: the function has **at
//! most one pointer parameter**. Then there is simply no sibling
//! pointer parameter for the `own` pointer to alias, so its `noalias`
//! holds regardless of what the caller passes. Functions with two or
//! more pointer parameters get no structural `noalias` (a per-call-site
//! aliasing analysis could recover it on the non-aliased majority — a
//! noted optimisation, deliberately omitted here for soundness and to
//! avoid the virtual-dispatch resolution traps); their authors can
//! still opt in per-param via `@noalias`.
//!
//! `nocapture` would also fit on `own<T>` pointers but is gated on a
//! per-param escape analysis we don't run yet; emitting it blindly
//! would lie to LLVM. The hook is left in place for that analysis.

use crate::hir_codegen::ctx::attr;
use axle_common::OwnershipKind;
use axle_hir::HirParameter;
use inkwell::context::Context;
use inkwell::types::BasicTypeEnum;
use inkwell::values::FunctionValue;

/// Apply `noalias` to an `own<T>` pointer parameter — but only when the
/// function has a single pointer parameter, so no sibling pointer can
/// alias it (see the module doc for why every-`own` would be unsound).
pub(in crate::hir_codegen) fn apply<'ctx>(
    context: &'ctx Context,
    llvm_fn: FunctionValue<'ctx>,
    params: &[HirParameter],
) {
    // Uniqueness proof: a lone pointer parameter has no sibling pointer
    // to alias. Two or more → a caller could alias them, so the
    // structural stamp is withheld (sound-by-default).
    if pointer_param_count(llvm_fn, params.len()) > 1 {
        return;
    }
    for (i, p) in params.iter().enumerate() {
        if !is_owned_pointer(p, llvm_fn, i) {
            continue;
        }
        // `param_attrs::annotated::apply` already emits `noalias` when
        // the user wrote `@noalias`; LLVM tolerates re-application
        // (idempotent), so we skip the dedup check here.
        attr::api::add_param_enum(context, llvm_fn, i, attr::names::PARAM_NOALIAS);
    }
}

/// Number of parameters that lower to an LLVM pointer type.
fn pointer_param_count(llvm_fn: FunctionValue, n: usize) -> usize {
    (0..n)
        .filter(|&i| {
            llvm_fn
                .get_nth_param(i as u32)
                .is_some_and(|v| matches!(v.get_type(), BasicTypeEnum::PointerType(_)))
        })
        .count()
}

fn is_owned_pointer(p: &HirParameter, llvm_fn: FunctionValue, index: usize) -> bool {
    if !matches!(p.ownership, OwnershipKind::Owned) {
        return false;
    }
    let Some(param_value) = llvm_fn.get_nth_param(index as u32) else {
        return false;
    };
    matches!(param_value.get_type(), BasicTypeEnum::PointerType(_))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_hir::HirType;
    use inkwell::attributes::{Attribute, AttributeLoc};
    use inkwell::context::Context;

    fn owned_ptr_param() -> HirParameter {
        HirParameter {
            ownership: OwnershipKind::Owned,
            ty: HirType::HeapOwned(Box::new(HirType::I32)),
            ..Default::default()
        }
    }

    fn has_noalias(f: FunctionValue, index: u32) -> bool {
        let kind = Attribute::get_named_enum_kind_id("noalias");
        f.get_enum_attribute(AttributeLoc::Param(index), kind)
            .is_some()
    }

    /// A lone `own` pointer parameter is provably unique → `noalias`.
    #[test]
    fn single_owned_pointer_gets_noalias() {
        let context = Context::create();
        let module = context.create_module("t");
        let ptr = context.ptr_type(inkwell::AddressSpace::default());
        let fn_ty = context.void_type().fn_type(&[ptr.into()], false);
        let f = module.add_function("one", fn_ty, None);
        apply(&context, f, &[owned_ptr_param()]);
        assert!(has_noalias(f, 0), "lone own pointer must get noalias");
    }

    /// Two pointer parameters could be handed aliasing arguments by the
    /// caller (`let b = a; f(a, b)`), so neither `own` pointer is
    /// stamped — the soundness fix for audit T-2.
    #[test]
    fn two_pointer_params_get_no_structural_noalias() {
        let context = Context::create();
        let module = context.create_module("t");
        let ptr = context.ptr_type(inkwell::AddressSpace::default());
        let fn_ty = context
            .void_type()
            .fn_type(&[ptr.into(), ptr.into()], false);
        let f = module.add_function("two", fn_ty, None);
        apply(&context, f, &[owned_ptr_param(), owned_ptr_param()]);
        assert!(
            !has_noalias(f, 0) && !has_noalias(f, 1),
            "two pointer params must not get structural noalias (could alias)"
        );
    }
}
