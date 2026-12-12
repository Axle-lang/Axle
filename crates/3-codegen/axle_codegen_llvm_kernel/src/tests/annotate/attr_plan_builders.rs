//! [`FnAttrPlan`] construction — how contributions merge into one slot and what the allocator plan states.

use axle_common::IntBits;

use crate::annotate::attr_plan::{
    allocator_plan, apply_allocator_attrs, AllocSizePlan, FnAttrPlan, ParamAttrPlan,
    ERR_ALLOCATOR_RETURNS_NON_POINTER, ERR_ALLOCATOR_SIZE_PARAM_NOT_INT,
};
use crate::annotate::attributes::AttrKind;
use crate::calls::FnParams;
use crate::ir::{Context, IrError};

/// The derivation side, with no LLVM in sight: several contributors reach
/// for the same parameter and their claims merge into one entry. Two
/// entries for one slot would each be applied, and the plan would no longer
/// be comparable to an expected value.
#[test]
fn test_fn_attr_plan_param_merges_contributions_into_one_slot() {
    let mut plan = FnAttrPlan::default();
    plan.param(1).attrs.push(AttrKind::Nonnull);
    plan.param(0).attrs.push(AttrKind::ReadonlyParam);
    plan.param(1).dereferenceable = Some(8);
    plan.param(1).attrs.push(AttrKind::Noalias);

    assert_eq!(plan.params.len(), 2, "one entry per named slot");
    assert_eq!(
        plan,
        FnAttrPlan {
            params: vec![
                ParamAttrPlan {
                    slot: 1,
                    attrs: vec![AttrKind::Nonnull, AttrKind::Noalias],
                    dereferenceable: Some(8),
                    ..Default::default()
                },
                ParamAttrPlan {
                    slot: 0,
                    attrs: vec![AttrKind::ReadonlyParam],
                    ..Default::default()
                },
            ],
            ..Default::default()
        },
        "a plan is comparable as a whole — that is what makes a derivation testable"
    );
}

/// The allocator role, as a value. Asserted by equality rather than by reading
/// printed IR, which is the reason the kernel models an attribute set as data:
/// a role that silently loses `noalias` is a role whose callers are optimised
/// against a fact that is no longer stated, and no substring search would say so.
#[test]
fn test_allocator_plan_states_every_fact_a_malloc_declaration_carries() {
    let plan = allocator_plan();
    assert_eq!(plan.ret.attrs, vec![AttrKind::Noalias]);
    assert_eq!(
        plan.allocsize,
        Some(AllocSizePlan {
            elt_size_arg: 0,
            num_elts_arg: None,
        })
    );
    assert_eq!(
        plan.fn_attrs,
        vec![AttrKind::Nounwind, AttrKind::Nofree, AttrKind::Willreturn]
    );
    assert!(
        plan.strings.is_empty() && plan.alloc_kind.is_none(),
        "`alloc-family` / `allockind` pair an allocator with a deallocator this plan does not name; claiming them asserts a relationship that does not hold"
    );
}

/// A callee that is not allocator-shaped is refused at the call. The size check
/// is not a nicety: `allocsize(0)` on a non-integer parameter is not valid IR,
/// so the alternative to this refusal is a module the verifier rejects far from
/// the line that caused it.
#[test]
fn test_apply_allocator_attrs_refuses_a_callee_that_is_not_one() {
    let ctx = Context::new();
    let module = ctx.open_module("not_allocators");
    let ptr_ty = ctx.types().pointer();

    let returns_int = module.declare_function(
        "returns_int",
        FnParams::new()
            .and(ctx.types().int(IntBits::B64))
            .fn_type(ctx.types().int(IntBits::B64)),
        None,
    );
    assert!(matches!(
        apply_allocator_attrs(ctx.types(), returns_int),
        Err(IrError::IllegalArgument {
            what: ERR_ALLOCATOR_RETURNS_NON_POINTER,
            ..
        })
    ));

    let sized_by_pointer = module.declare_function(
        "sized_by_ptr",
        FnParams::new().and(ptr_ty).fn_type(ptr_ty),
        None,
    );
    assert!(matches!(
        apply_allocator_attrs(ctx.types(), sized_by_pointer),
        Err(IrError::IllegalArgument {
            what: ERR_ALLOCATOR_SIZE_PARAM_NOT_INT,
            ..
        })
    ));

    let real = module.declare_function(
        "real",
        FnParams::new()
            .and(ctx.types().int(IntBits::B64))
            .fn_type(ptr_ty),
        None,
    );
    assert!(apply_allocator_attrs(ctx.types(), real).is_ok());
    assert!(module.ir_text().contains("noalias ptr @real"));
}
