//! Unit tests of the `precheck` module.

use axle_common::span_width::SpanWidth;
use axle_diagnostics::Span;
use axle_hir_core::ids::{HirNodeId, ParamId};
use axle_hir_core::ty::{ArraySize, HirType};
use axle_hir_core::verdict::{HirLenSource, HirPrecheckWindow};

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirParameter, HirProgram};
use axle_hir::stmt::{
    HirBlock, HirBoundsPrecheck, HirPrecheckLevel, HirStmt, HirStmtKind, HirWhileStmt,
};

use axle_codegen_llvm_kernel::ir::Context;

use crate::compile_hir_to_module;
use crate::error::{msg, CodegenError};
use crate::labels;

/// The parameters the fixtures read: the array, the access base, and the
/// limit of the outer and of the inner level.
const ARRAY_PARAM: u32 = 0;
const BASE_PARAM: u32 = 1;
const LIMIT_PARAM: u32 = 2;
const INNER_LIMIT_PARAM: u32 = 3;
/// The offsets one iteration reaches past the base. Both are non-zero so
/// that adding them to the base is never folded away.
const WINDOW_LOW: i64 = 1;
const WINDOW_HIGH: i64 = 3;
/// Elements one access spans, distinct from the window and from 1 so each
/// appears once in the IR as itself.
const WIDE_EXTENT: u32 = 4;
/// The step of a level that skips elements.
const STRIDED_STEP: u32 = 4;
/// 2^31: the ceiling an index computed in 32 bits must stay under.
const INDEX_LIMIT: i64 = 2_147_483_648;

fn expr(ty: HirType, kind: HirExprKind) -> HirExpr {
    HirExpr::new(HirNodeId::new(0), Span::dummy(), ty, kind)
}

fn param_ref(id: u32, ty: HirType) -> HirExpr {
    expr(ty, HirExprKind::Param(ParamId::new(id)))
}

fn dynamic_array() -> HirType {
    HirType::Array {
        elem: Box::new(HirType::I32),
        size: ArraySize::Dynamic,
    }
}

/// A level that starts at the literal 0 and runs below parameter `limit`.
fn level(limit: u32) -> HirPrecheckLevel {
    HirPrecheckLevel {
        first: expr(HirType::I32, HirExprKind::IntLiteral(0)),
        limit: param_ref(limit, HirType::I32),
        step: 1,
        stride: 1,
    }
}

/// One group over one level, formed in 64 bits, with every optional
/// obligation off.
fn precheck() -> HirBoundsPrecheck {
    HirBoundsPrecheck {
        receiver: param_ref(ARRAY_PARAM, dynamic_array()),
        len_source: HirLenSource::Header,
        levels: vec![level(LIMIT_PARAM)],
        base: param_ref(BASE_PARAM, HirType::I32),
        window: HirPrecheckWindow {
            lo: WINDOW_LOW,
            hi: WINDOW_HIGH,
        },
        extent: 1,
        index_limit: None,
        width: SpanWidth::Bits64,
    }
}

/// `precheck()` with its single level replaced by `level`.
fn with_level(level: HirPrecheckLevel) -> HirBoundsPrecheck {
    HirBoundsPrecheck {
        levels: vec![level],
        ..precheck()
    }
}

/// `fn f(arr, base, n, m) { while (false) { } }` carrying `prechecks`, which
/// the loop builder emits in the preheader.
fn program(prechecks: Vec<HirBoundsPrecheck>) -> HirProgram {
    let param = |id: u32, name: &str, ty: HirType| HirParameter {
        id: ParamId::new(id),
        name: name.into(),
        ty,
        ..Default::default()
    };
    let never = HirWhileStmt {
        condition: expr(HirType::Bool, HirExprKind::BoolLiteral(false)),
        body: HirBlock::new(Vec::new(), Span::dummy()),
        bounds_prechecks: prechecks,
        meta: Default::default(),
    };
    let mut hir = HirProgram::new();
    hir.push_function(HirFunction {
        name: "f".into(),
        params: vec![
            param(ARRAY_PARAM, "arr", dynamic_array()),
            param(BASE_PARAM, "base", HirType::I32),
            param(LIMIT_PARAM, "n", HirType::I32),
            param(INNER_LIMIT_PARAM, "m", HirType::I32),
        ],
        return_type: HirType::Unit,
        body: HirBlock::new(
            vec![HirStmt::new(HirStmtKind::While(never), Span::dummy())],
            Span::dummy(),
        ),
        span: Span::dummy(),
        ..Default::default()
    });
    hir
}

fn ir_of(prechecks: Vec<HirBoundsPrecheck>) -> String {
    let ctx = Context::new();
    let module =
        compile_hir_to_module(&program(prechecks), &ctx, "t").expect("the program compiles");
    module.verify().expect("the emitted IR verifies");
    module.ir_text()
}

fn internal_messages_of(prechecks: Vec<HirBoundsPrecheck>) -> Vec<String> {
    let ctx = Context::new();
    let errors = compile_hir_to_module(&program(prechecks), &ctx, "t")
        .expect_err("the program must be refused");
    errors
        .into_iter()
        .filter_map(|e| match e {
            CodegenError::Internal { message } => Some(message),
            _ => None,
        })
        .collect()
}

fn oob_calls(ir: &str) -> Vec<&str> {
    ir.lines()
        .filter(|l| l.contains(" call ") && l.contains("@axle_panic_oob"))
        .collect()
}

/// The predicate (`slt`, `sgt`, …) of every compare the precheck names as a
/// bounds compare, in emission order.
fn compare_predicates(ir: &str) -> Vec<&str> {
    let prefix = format!("%{}", labels::LL_IDX_BOUNDS_CMP);
    ir.lines()
        .filter(|l| l.trim_start().starts_with(&prefix))
        .filter_map(|l| l.split("= icmp ").nth(1))
        .filter_map(|rest| rest.split_whitespace().next())
        .collect()
}

/// The `add` instructions that define a value named `%name…`.
fn additions_defining<'a>(ir: &'a str, name: &str) -> Vec<&'a str> {
    let prefix = format!("%{name}");
    ir.lines()
        .filter(|l| l.trim_start().starts_with(&prefix) && l.contains("= add "))
        .collect()
}

/// The offset of the first line starting with `label`.
fn label_line(ir: &str, label: &str) -> usize {
    ir.lines()
        .position(|l| l.starts_with(label))
        .unwrap_or_else(|| panic!("no block {label} — IR:\n{ir}"))
}

/// With no precheck stamped the preheader holds no trap and no guard.
#[test]
fn test_emit_bounds_prechecks_empty_slice_emits_nothing() {
    let ir = ir_of(Vec::new());
    assert!(oob_calls(&ir).is_empty(), "IR was:\n{ir}");
    assert!(!ir.contains(labels::LL_IDX_NONVACUOUS_BB), "IR was:\n{ir}");
}

/// One group owes a lower bound (`min < 0` traps) and an upper bound
/// (`max + extent > length` traps), in that order, behind the level's own
/// `first < limit` test.
#[test]
fn test_emit_bounds_prechecks_one_group_traps_below_zero_then_past_the_length() {
    let ir = ir_of(vec![precheck()]);
    assert_eq!(oob_calls(&ir).len(), 2, "IR was:\n{ir}");
    assert_eq!(
        compare_predicates(&ir),
        vec!["slt", "slt", "sgt"],
        "the level test, then min < 0, then reach > length — IR was:\n{ir}",
    );
}

/// A stamped index limit is a third obligation: `max + 1 > limit` traps too.
#[test]
fn test_emit_bounds_prechecks_index_limit_adds_a_trap_against_the_limit() {
    let stamped = HirBoundsPrecheck {
        index_limit: Some(INDEX_LIMIT),
        ..precheck()
    };
    let ir = ir_of(vec![stamped]);
    assert_eq!(oob_calls(&ir).len(), 3, "IR was:\n{ir}");
    assert_eq!(
        compare_predicates(&ir),
        vec!["slt", "slt", "sgt", "sgt"],
        "IR was:\n{ir}",
    );
    assert!(
        ir.contains(&INDEX_LIMIT.to_string()),
        "the limit must appear as the compare's bound — IR was:\n{ir}",
    );
}

/// The limit compares one past the highest index, not the access's extent:
/// the elided access wraps at its own width on the index itself.
#[test]
fn test_emit_bounds_prechecks_index_limit_compares_one_past_the_maximum() {
    let stamped = HirBoundsPrecheck {
        extent: WIDE_EXTENT,
        index_limit: Some(INDEX_LIMIT),
        levels: vec![HirPrecheckLevel {
            stride: 0,
            ..level(LIMIT_PARAM)
        }],
        ..precheck()
    };
    let ir = ir_of(vec![stamped]);
    let reach = additions_defining(&ir, labels::LL_ADD);
    assert!(
        reach
            .iter()
            .any(|l| l.contains(&format!("%{}, {WIDE_EXTENT}", labels::LL_IDX_SPAN_MAX))),
        "the length check reaches max + extent — IR was:\n{ir}",
    );
    assert!(
        reach
            .iter()
            .any(|l| l.ends_with(&format!("%{}, 1", labels::LL_IDX_SPAN_MAX))),
        "the limit check reaches max + 1 — IR was:\n{ir}",
    );
}

/// Every stamped group is checked: two groups, two pairs of traps.
#[test]
fn test_emit_bounds_prechecks_each_group_is_checked() {
    let ir = ir_of(vec![precheck(), precheck()]);
    assert_eq!(oob_calls(&ir).len(), 4, "IR was:\n{ir}");
}

/// The span and the traps sit inside the level's non-vacuity block: a loop
/// that runs no iteration branches over the whole check, from the preheader
/// straight to the join.
#[test]
fn test_emit_bounds_prechecks_span_and_traps_sit_behind_the_levels_own_test() {
    let ir = ir_of(vec![precheck()]);
    let open = label_line(&ir, &format!("{}:", labels::LL_IDX_NONVACUOUS_BB));
    let span_start = ir
        .lines()
        .position(|l| {
            l.trim_start()
                .starts_with(&format!("%{}", labels::LL_IDX_SPAN_MIN))
        })
        .expect("the check forms a span");
    let first_trap = ir
        .lines()
        .position(|l| l.contains(" call ") && l.contains("@axle_panic_oob"))
        .expect("the check traps");
    assert!(
        open < span_start && span_start < first_trap,
        "the span and the trap must follow the guard's work block — IR was:\n{ir}",
    );
    let skips_the_check = ir.lines().any(|l| {
        l.contains("br i1")
            && l.contains(&format!("label %{},", labels::LL_IDX_NONVACUOUS_BB))
            && l.contains(&format!("label %{}", labels::LL_IDX_NONVACUOUS_JOIN_BB))
    });
    assert!(
        skips_the_check,
        "a level that runs no iteration must branch to the join — IR was:\n{ir}",
    );
}

/// A nest's inner bounds are evaluated inside the outer level's guard: before
/// the first guard block only the outer level's own test has run.
#[test]
fn test_emit_bounds_prechecks_inner_level_is_lowered_inside_the_outer_guard() {
    let nested = HirBoundsPrecheck {
        levels: vec![level(LIMIT_PARAM), level(INNER_LIMIT_PARAM)],
        ..precheck()
    };
    let ir = ir_of(vec![nested]);
    let open = label_line(&ir, &format!("{}:", labels::LL_IDX_NONVACUOUS_BB));
    let before_guard = ir.lines().take(open).collect::<Vec<_>>().join("\n");
    assert_eq!(
        compare_predicates(&before_guard),
        vec!["slt"],
        "only the outer level's test may precede its guard — IR was:\n{ir}",
    );
    let guard_blocks = ir
        .lines()
        .filter(|l| {
            l.starts_with(labels::LL_IDX_NONVACUOUS_BB)
                && !l.starts_with(labels::LL_IDX_NONVACUOUS_JOIN_BB)
        })
        .count();
    assert_eq!(guard_blocks, 2, "one guard block per level — IR was:\n{ir}");
}

/// An operand narrow enough keeps the span in 64 bits: no 128-bit integer
/// is formed.
#[test]
fn test_emit_bounds_prechecks_narrow_width_forms_the_span_in_64_bits() {
    let ir = ir_of(vec![precheck()]);
    // The module's data layout names the type too: only an instruction
    // forming a value of it is the claim.
    assert!(!ir.contains("to i128"), "IR was:\n{ir}");
    assert!(!ir.contains(" i128 %"), "IR was:\n{ir}");
}

/// The default width holds every admitted span, and the reported index is
/// truncated back to the runtime's width.
#[test]
fn test_emit_bounds_prechecks_wide_width_forms_the_span_in_128_bits() {
    let wide = HirBoundsPrecheck {
        width: SpanWidth::Bits128,
        ..precheck()
    };
    let ir = ir_of(vec![wide]);
    assert!(ir.contains("sext i32"), "IR was:\n{ir}");
    assert!(ir.contains("to i128"), "IR was:\n{ir}");
    assert!(
        ir.contains("trunc i128"),
        "the reported index must be narrowed again — IR was:\n{ir}",
    );
}

/// A unit step needs no division: the last iteration is `limit - first - 1`.
#[test]
fn test_emit_bounds_prechecks_unit_step_forms_the_last_iteration_without_division() {
    let ir = ir_of(vec![precheck()]);
    assert!(!ir.contains("udiv"), "IR was:\n{ir}");
}

/// A stepped level counts its iterations by dividing the distance by the step.
#[test]
fn test_emit_bounds_prechecks_strided_step_divides_the_distance_by_the_step() {
    let stepped = with_level(HirPrecheckLevel {
        step: STRIDED_STEP,
        ..level(LIMIT_PARAM)
    });
    let ir = ir_of(vec![stepped]);
    let division = ir
        .lines()
        .find(|l| {
            l.trim_start()
                .starts_with(&format!("%{} = udiv", labels::LL_IDX_SPAN_LAST))
        })
        .unwrap_or_else(|| panic!("a stepped level divides — IR was:\n{ir}"));
    assert!(
        division.ends_with(&format!(", {STRIDED_STEP}")),
        "the divisor is the step — line: {division}",
    );
}

/// A level whose stride is positive only raises the maximum.
#[test]
fn test_emit_bounds_prechecks_rising_stride_extends_the_maximum_only() {
    let ir = ir_of(vec![precheck()]);
    assert_eq!(
        additions_defining(&ir, labels::LL_IDX_SPAN_MAX).len(),
        2,
        "IR was:\n{ir}",
    );
    assert_eq!(
        additions_defining(&ir, labels::LL_IDX_SPAN_MIN).len(),
        1,
        "IR was:\n{ir}",
    );
}

/// A level whose stride is negative only lowers the minimum.
#[test]
fn test_emit_bounds_prechecks_falling_stride_extends_the_minimum_only() {
    let falling = with_level(HirPrecheckLevel {
        stride: -1,
        ..level(LIMIT_PARAM)
    });
    let ir = ir_of(vec![falling]);
    assert_eq!(
        additions_defining(&ir, labels::LL_IDX_SPAN_MIN).len(),
        2,
        "IR was:\n{ir}",
    );
    assert_eq!(
        additions_defining(&ir, labels::LL_IDX_SPAN_MAX).len(),
        1,
        "IR was:\n{ir}",
    );
}

/// A level the index does not depend on contributes no term to the span: no
/// iteration count is formed for it.
#[test]
fn test_emit_bounds_prechecks_level_with_zero_stride_forms_no_span_term() {
    let still = with_level(HirPrecheckLevel {
        stride: 0,
        ..level(LIMIT_PARAM)
    });
    let ir = ir_of(vec![still]);
    assert!(!ir.contains("= mul "), "IR was:\n{ir}");
    assert!(!ir.contains("= sub "), "IR was:\n{ir}");
}

/// A group with no level has no loop to be checked in: a typed refusal.
#[test]
fn test_emit_bounds_prechecks_group_without_a_level_is_refused() {
    let levelless = HirBoundsPrecheck {
        levels: Vec::new(),
        ..precheck()
    };
    let messages = internal_messages_of(vec![levelless]);
    assert!(
        messages.iter().any(|m| m == msg::PRECHECK_WITHOUT_LEVEL),
        "expected the no-level refusal, got: {messages:?}",
    );
}

/// An unstamped length source is refused: the hoist gate and the stamp
/// disagree, and no header is guessed.
#[test]
fn test_emit_bounds_prechecks_unstamped_length_source_is_refused() {
    let unstamped = HirBoundsPrecheck {
        len_source: HirLenSource::Unknown,
        ..precheck()
    };
    let messages = internal_messages_of(vec![unstamped]);
    assert!(
        messages
            .iter()
            .any(|m| m == msg::HOISTED_PRECHECK_LENGTH_UNSTAMPED),
        "expected the unstamped-length refusal, got: {messages:?}",
    );
}
