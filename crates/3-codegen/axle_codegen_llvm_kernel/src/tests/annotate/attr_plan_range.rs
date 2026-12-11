//! `range` in an [`FnAttrPlan`] — what LLVM prints for each window, and the
//! slots the plan refuses to put one on.
//!
//! The printed text is the reading that matters here: LLVM spells a range as
//! signed numbers over the half-open set, so a window reaching the top of its
//! type prints a wrapped end, and an end computed one past the top of the type
//! without wrapping would print as another value entirely.

use inkwell::attributes::AttributeLoc;

use axle_common::{IntBits, IntKind};

use crate::annotate::attr_plan::{apply_fn_plan, FnAttrPlan, ParamAttrPlan, ReturnAttrPlan};
use crate::annotate::attributes::ValueRange;
use crate::builder::sealed::Wraps;
use crate::calls::FnParams;
use crate::ir::{Context, Function, IrError};
use crate::module::Module;

/// `fn f(iN) -> iN` for the integer `bits` wide.
fn int_identity<'ctx>(ctx: &'ctx Context, module: &Module<'ctx>, bits: IntBits) -> Function<'ctx> {
    let int = ctx.types().int(bits);
    module.declare_function("f", FnParams::new().and(int).fn_type(int), None)
}

/// A plan stating `range` on parameter 0 and on the result.
fn plan_of(range: ValueRange) -> FnAttrPlan {
    FnAttrPlan {
        params: vec![ParamAttrPlan {
            slot: 0,
            range: Some(range),
            ..Default::default()
        }],
        ret: ReturnAttrPlan {
            range: Some(range),
            ..Default::default()
        },
        ..Default::default()
    }
}

/// The IR text of `f` after a plan stating `kind`'s window `lo..=hi` on both its
/// parameter and its result.
fn printed(kind: IntKind, lo: i128, hi: i128) -> String {
    let ctx = Context::new();
    let module = ctx.open_module("range_plan");
    let f = int_identity(&ctx, &module, kind.width());
    let range = ValueRange::of(kind, lo, hi).expect("a proper window is a range");
    apply_fn_plan(ctx.types(), f, &plan_of(range)).expect("a range on an integer slot applies");
    assert_valid!(module);
    module.ir_text()
}

/// The attribute lands on both positions, in the integer's own width.
#[test]
fn test_apply_fn_plan_states_a_range_on_an_integer_parameter_and_result() {
    let ir = printed(IntKind::I32, 0, 27);
    assert_eq!(
        ir.matches("range(i32 0, 28)").count(),
        2,
        "one on the parameter, one on the return:\n{ir}"
    );
}

/// Each window prints as the half-open set LLVM reads, with a negative lower
/// bound signed and a top-of-type end wrapped.
#[test]
fn test_apply_fn_plan_prints_the_window_at_its_boundaries() {
    let i64_max = i64::MAX as i128;
    let u64_max = u64::MAX as i128;
    for (kind, lo, hi, expected) in [
        (IntKind::I32, -5, 4, "range(i32 -5, 5)"),
        (IntKind::I32, 3, 3, "range(i32 3, 4)"),
        (
            IntKind::I64,
            0,
            i64_max,
            "range(i64 0, -9223372036854775808)",
        ),
        (IntKind::U8, 0, 254, "range(i8 0, -1)"),
        (IntKind::U8, 1, 255, "range(i8 1, 0)"),
        (IntKind::U64, 1, u64_max, "range(i64 1, 0)"),
    ] {
        let ir = printed(kind, lo, hi);
        assert!(
            ir.contains(expected),
            "{kind:?} {lo}..={hi} must print `{expected}`:\n{ir}"
        );
    }
}

/// A slot that is not an integer of the range's width is refused whole, so the
/// verifier never sees a range on a pointer or on the wrong width.
#[test]
fn test_apply_fn_plan_refuses_a_range_on_the_wrong_slot_and_attaches_nothing() {
    let ctx = Context::new();
    let module = ctx.open_module("range_refused");
    let ptr = ctx.types().pointer();
    let int64 = ctx.types().int(IntBits::B64);
    let f = module.declare_function("f", FnParams::new().and(int64).and(ptr).fn_type(ptr), None);
    let narrow = ValueRange::of(IntKind::I32, 0, 27).expect("a proper window");
    let wide = ValueRange::of(IntKind::I64, 0, 27).expect("a proper window");
    let refused = [
        (
            "a 32-bit range on a 64-bit parameter",
            plan_on_param(0, narrow),
        ),
        ("a range on a pointer parameter", plan_on_param(1, wide)),
        ("a range on a pointer result", plan_on_result(wide)),
    ];
    for (what, plan) in refused {
        assert!(
            matches!(
                apply_fn_plan(ctx.types(), f, &plan),
                Err(IrError::Shape { .. })
            ),
            "{what} must be refused"
        );
        for loc in [
            AttributeLoc::Param(0),
            AttributeLoc::Param(1),
            AttributeLoc::Return,
        ] {
            assert_eq!(
                f.llvm().count_attributes(loc),
                0,
                "{what} must leave {loc:?} bare"
            );
        }
    }
}

fn plan_on_param(slot: u32, range: ValueRange) -> FnAttrPlan {
    FnAttrPlan {
        params: vec![ParamAttrPlan {
            slot,
            range: Some(range),
            ..Default::default()
        }],
        ..Default::default()
    }
}

fn plan_on_result(range: ValueRange) -> FnAttrPlan {
    FnAttrPlan {
        ret: ReturnAttrPlan {
            range: Some(range),
            ..Default::default()
        },
        ..Default::default()
    }
}
