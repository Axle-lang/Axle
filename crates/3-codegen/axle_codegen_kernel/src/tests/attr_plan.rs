//! [`FnAttrPlan`] / [`apply_fn_plan`] — the plan is data, and applying it
//! lands every attribute at the position the plan names.
//!
//! Attribute tests that search the printed IR for a substring cannot tell
//! `nonnull` on parameter 0 from `nonnull` on parameter 1; that is the
//! failure this engine is meant to remove, so the assertions here count
//! attributes **per position** instead.

use inkwell::attributes::AttributeLoc;

use axle_common::IntBits;

use crate::attr_plan::{
    allocator_plan, apply_allocator_attrs, apply_fn_plan, AllocSizePlan, FnAttrPlan, ParamAttrPlan,
    ReturnAttrPlan, ERR_ALLOCATOR_RETURNS_NON_POINTER, ERR_ALLOCATOR_SIZE_PARAM_NOT_INT,
};
use crate::attributes::{Access, AllocFnKind, AttrKind, MemoryEffectSpec};
use crate::builder::sealed::Wraps;
use crate::calls::FnParams;
use crate::ir::{Context, Function, IrError};
use crate::module::Module;

/// How many attributes sit at `at`. The engine's whole claim is *where* each
/// one landed, and LLVM's per-position count is the only reading that
/// distinguishes slot 0 from slot 1 — so this test names LLVM's position
/// directly, once, rather than at each assertion.
fn attr_count(f: Function<'_>, at: AttributeLoc) -> u32 {
    f.llvm().count_attributes(at)
}

/// LLVM's numeric id for `fastcc`, the one convention the back-end selects.
const FASTCC: u32 = 8;

/// `fn f(i64, ptr) -> ptr` — two parameters of different shapes, so a plan
/// naming slot 1 is distinguishable from one naming slot 0, and slot 0 is
/// the integer `allocsize` must point at.
fn size_and_ptr_params_fn<'ctx>(ctx: &'ctx Context) -> (Module<'ctx>, Function<'ctx>) {
    let module = ctx.open_module("attr_plan");
    let ptr_ty = ctx.types().pointer();
    let f = module.declare_function(
        "f",
        FnParams::new()
            .and(ctx.types().int(IntBits::B64))
            .and(ptr_ty)
            .fn_type(ptr_ty),
        None,
    );
    (module, f)
}

/// A plan exercising every field at once: each position ends up carrying
/// exactly the attributes the plan put there, and none of the others.
#[test]
fn test_apply_fn_plan_lands_every_attribute_at_its_declared_position() {
    let ctx = Context::new();
    let (module, f) = size_and_ptr_params_fn(&ctx);

    let plan = FnAttrPlan {
        fn_attrs: vec![AttrKind::Nounwind, AttrKind::Willreturn],
        memory: Some(MemoryEffectSpec {
            argmem: Access::Read,
            inaccessible: Access::None,
            errno: Access::None,
            other: Access::None,
        }),
        allocsize: Some(AllocSizePlan {
            elt_size_arg: 0,
            num_elts_arg: None,
        }),
        alloc_kind: Some(AllocFnKind::FRESH_UNINITIALIZED),
        strings: vec![("target-cpu".to_string(), "x86-64".to_string())],
        call_conv: Some(FASTCC),
        // Only slot 1 — slot 0 must come out bare.
        params: vec![ParamAttrPlan {
            slot: 1,
            attrs: vec![AttrKind::Nonnull, AttrKind::Noalias],
            dereferenceable: Some(16),
            align: Some(8),
        }],
        ret: ReturnAttrPlan {
            attrs: vec![AttrKind::Noundef],
            dereferenceable: Some(32),
        },
    };
    apply_fn_plan(ctx.types(), f, &plan).expect("a well-formed plan applies");

    assert_eq!(
        attr_count(f, AttributeLoc::Function),
        6,
        "function position: 2 enum + memory + allocsize + allockind + 1 string"
    );
    assert_eq!(
        attr_count(f, AttributeLoc::Param(0)),
        0,
        "slot 0 was not named by the plan and must stay bare"
    );
    assert_eq!(
        attr_count(f, AttributeLoc::Param(1)),
        4,
        "slot 1: 2 enum + dereferenceable + align"
    );
    assert_eq!(
        attr_count(f, AttributeLoc::Return),
        2,
        "return position: 1 enum + dereferenceable"
    );
    assert_eq!(
        f.call_convention(),
        FASTCC,
        "the plan's calling convention must reach the declaration"
    );
    assert_valid!(module);
}

/// Degenerate plan: empty. Stating nothing is not the same as stating the
/// defaults — an empty plan must leave the function exactly as declared.
#[test]
fn test_apply_fn_plan_with_an_empty_plan_attaches_nothing() {
    let ctx = Context::new();
    let (module, f) = size_and_ptr_params_fn(&ctx);
    let before = f.call_convention();

    apply_fn_plan(ctx.types(), f, &FnAttrPlan::default()).expect("an empty plan applies");

    for loc in [
        AttributeLoc::Function,
        AttributeLoc::Param(0),
        AttributeLoc::Param(1),
        AttributeLoc::Return,
    ] {
        assert_eq!(
            attr_count(f, loc),
            0,
            "an empty plan must attach nothing at {loc:?}"
        );
    }
    assert_eq!(
        f.call_convention(),
        before,
        "an empty plan must not change the calling convention"
    );
    assert_valid!(module);
}

/// Degenerate slot: a parameter index the function does not have. LLVM
/// indexes parameter attributes positionally, so this is refused — and
/// refused *before* anything is attached, so a bad plan cannot half-apply.
#[test]
fn test_apply_fn_plan_with_a_slot_past_arity_is_a_shape_error() {
    let ctx = Context::new();
    let (_module, f) = size_and_ptr_params_fn(&ctx);

    let plan = FnAttrPlan {
        fn_attrs: vec![AttrKind::Nounwind],
        params: vec![ParamAttrPlan {
            slot: 2,
            attrs: vec![AttrKind::Nonnull],
            ..Default::default()
        }],
        ..Default::default()
    };
    match apply_fn_plan(ctx.types(), f, &plan) {
        Err(IrError::Shape { invariant: msg, .. }) => assert!(
            msg.contains("arity"),
            "the refusal must name the arity; got: {msg}"
        ),
        other => panic!("slot 2 of a 2-parameter function must be refused, got {other:?}"),
    }
    assert_eq!(
        attr_count(f, AttributeLoc::Function),
        0,
        "the arity check must run before any attachment"
    );
}

/// Degenerate plan: two entries claiming one slot. `FnAttrPlan::param` is the
/// merge door, but the fields are `pub` and the plan derives `Default`, so a
/// literal aggregate reaches the duplicate without it — and applying both
/// would land the second attribute set on top of the first, with nothing
/// naming the row that did it.
#[test]
fn test_apply_fn_plan_with_two_entries_for_one_slot_is_a_shape_error() {
    let ctx = Context::new();
    let (_module, f) = size_and_ptr_params_fn(&ctx);

    // Slot 1 is within arity, so only the duplicate can be what refuses this.
    let plan = FnAttrPlan {
        params: vec![
            ParamAttrPlan {
                slot: 1,
                attrs: vec![AttrKind::Nonnull],
                ..Default::default()
            },
            ParamAttrPlan {
                slot: 1,
                attrs: vec![AttrKind::Noalias],
                ..Default::default()
            },
        ],
        ..Default::default()
    };
    match apply_fn_plan(ctx.types(), f, &plan) {
        Err(IrError::Shape { invariant: msg, .. }) => assert!(
            msg.contains("slot"),
            "the refusal must name the duplicated slot; got: {msg}"
        ),
        other => panic!("two entries for slot 1 must be refused, got {other:?}"),
    }
    assert_eq!(
        attr_count(f, AttributeLoc::Param(1)),
        0,
        "the duplicate check must run before any attachment"
    );
}

/// `allocsize` names *arguments*, not a size, so an index past the arity is
/// as malformed as a parameter slot past it — and it is the one operand a
/// caller derives from a table rather than from the signature in front of
/// it, which is where an index and a declaration drift apart.
#[test]
fn test_apply_fn_plan_with_an_allocsize_operand_past_arity_is_a_shape_error() {
    let ctx = Context::new();

    // Both operands are checked: `elt_size_arg` alone, then the `calloc`
    // shape's `num_elts_arg`, whose second index is the easier one to
    // over-count.
    for alloc in [
        AllocSizePlan {
            elt_size_arg: 2,
            num_elts_arg: None,
        },
        AllocSizePlan {
            elt_size_arg: 0,
            num_elts_arg: Some(2),
        },
    ] {
        let (_module, f) = size_and_ptr_params_fn(&ctx);
        let plan = FnAttrPlan {
            fn_attrs: vec![AttrKind::Nounwind],
            allocsize: Some(alloc),
            ..Default::default()
        };
        match apply_fn_plan(ctx.types(), f, &plan) {
            Err(IrError::Shape { invariant: msg, .. }) => assert!(
                msg.contains("allocsize"),
                "the refusal must name the operand; got: {msg}"
            ),
            other => panic!("{alloc:?} on a 2-parameter function must be refused, got {other:?}"),
        }
        assert_eq!(
            attr_count(f, AttributeLoc::Function),
            0,
            "the allocsize check must run before any attachment"
        );
    }
}

/// Degenerate operand: an `align` that is not a power of two. LLVM would
/// reject it at `verify()`, module-wide and far from here; the plan is
/// refused at the stamping site instead.
#[test]
fn test_apply_fn_plan_with_a_malformed_align_is_a_shape_error() {
    let ctx = Context::new();
    let (_module, f) = size_and_ptr_params_fn(&ctx);

    for bad in [0, 3] {
        let plan = FnAttrPlan {
            params: vec![ParamAttrPlan {
                slot: 0,
                align: Some(bad),
                ..Default::default()
            }],
            ..Default::default()
        };
        assert!(
            matches!(
                apply_fn_plan(ctx.types(), f, &plan),
                Err(IrError::Shape { .. })
            ),
            "align({bad}) must be refused"
        );
    }
}

/// A refused plan attaches **nothing** — including the attributes that sit
/// *before* the offending one in application order.
///
/// The bad operand here is an `align` on a parameter, which is applied last;
/// the function attribute, the string, the calling convention and the
/// earlier parameter attributes all precede it. Checking each operand at its
/// own attachment site leaves every one of those on the function, so a
/// caller that treats the error as recoverable is looking at a function
/// carrying part of a rejected attribute set. Validating the plan whole is
/// what makes the operation atomic.
#[test]
fn test_apply_fn_plan_refused_plan_attaches_nothing_at_any_position() {
    let ctx = Context::new();
    let (_module, f) = size_and_ptr_params_fn(&ctx);
    let conv_before = f.call_convention();

    let plan = FnAttrPlan {
        fn_attrs: vec![AttrKind::Nounwind, AttrKind::Willreturn],
        memory: None,
        allocsize: None,
        alloc_kind: None,
        strings: vec![("target-cpu".to_string(), "x86-64".to_string())],
        call_conv: Some(FASTCC),
        params: vec![ParamAttrPlan {
            slot: 1,
            attrs: vec![AttrKind::Nonnull],
            dereferenceable: Some(16),
            // Applied after everything above — and not a power of two.
            align: Some(3),
        }],
        ret: ReturnAttrPlan {
            attrs: vec![AttrKind::Noundef],
            dereferenceable: Some(32),
        },
    };
    assert!(
        matches!(
            apply_fn_plan(ctx.types(), f, &plan),
            Err(IrError::Shape { .. })
        ),
        "align(3) must be refused"
    );

    for loc in [
        AttributeLoc::Function,
        AttributeLoc::Param(0),
        AttributeLoc::Param(1),
        AttributeLoc::Return,
    ] {
        assert_eq!(
            attr_count(f, loc),
            0,
            "a refused plan must leave {loc:?} exactly as it was found"
        );
    }
    assert_eq!(
        f.call_convention(),
        conv_before,
        "a refused plan must not have changed the calling convention"
    );
}

/// The refusal names *which* slot and *which* operand. "A slot is past the
/// arity" over a plan with a dozen parameters is a bisect; the datum only
/// the kernel held travels with the error instead of being dropped at the
/// boundary.
#[test]
fn test_apply_fn_plan_refusal_carries_the_offending_slot() {
    let ctx = Context::new();
    let (_module, f) = size_and_ptr_params_fn(&ctx);

    let plan = FnAttrPlan {
        params: vec![ParamAttrPlan {
            slot: 7,
            attrs: vec![AttrKind::Nonnull],
            ..Default::default()
        }],
        ..Default::default()
    };
    let Err(IrError::Shape { detail, .. }) = apply_fn_plan(ctx.types(), f, &plan) else {
        panic!("slot 7 of a 2-parameter function must be refused");
    };
    let detail = detail.expect("the offending slot must ride along with the refusal");
    assert!(
        detail.contains('7') && detail.contains('2'),
        "the detail must name the slot and the arity; got {detail:?}"
    );
}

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
                    align: None,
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
