//! Unit tests of the `loops` module: the unroll directive's hint mapping, the
//! site `!llvm.loop` lands on, the condition-less `for`, and the counted range
//! header.

use std::num::NonZeroU32;

use axle_common::VectorizeHint;
use axle_diagnostics::Span;
use axle_hir_core::ids::{HirNodeId, LocalId, ParamId};
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{LoopUnrollDirective, RangeSignedness};

use axle_hir::expr::{HirExpr, HirExprKind, HirRangeBinary};
use axle_hir::program::{HirFunction, HirParameter, HirProgram};
use axle_hir::stmt::{
    HirBlock, HirDoWhileStmt, HirForLoopStmt, HirForOfStmt, HirForPattern, HirStmt, HirStmtKind,
    HirWhileStmt,
};

use axle_codegen_llvm_kernel::ir::Context;

use super::lowerers::vectorize_hint_from_directive;
use super::shape::LoopShape;
use crate::compile_hir_to_module;
use crate::error::CodegenError;
use crate::labels;

fn sp() -> Span {
    Span::dummy()
}

fn int_lit(value: i128, ty: HirType) -> HirExpr {
    HirExpr::new(HirNodeId::new(0), sp(), ty, HirExprKind::IntLiteral(value))
}

fn bool_lit(value: bool) -> HirExpr {
    HirExpr::new(
        HirNodeId::new(0),
        sp(),
        HirType::Bool,
        HirExprKind::BoolLiteral(value),
    )
}

fn param_ref(ty: HirType) -> HirExpr {
    HirExpr::new(
        HirNodeId::new(0),
        sp(),
        ty,
        HirExprKind::Param(ParamId::new(0)),
    )
}

/// The first parameter, named `n`, of type `ty`.
fn param(ty: HirType) -> HirParameter {
    HirParameter {
        id: ParamId::new(0),
        name: "n".into(),
        ty,
        ..Default::default()
    }
}

/// Lowers `fn f(params) : void { body }`, verifies it and returns the IR text.
fn ir_of(body: Vec<HirStmt>, params: Vec<HirParameter>) -> String {
    let f = HirFunction {
        name: "f".into(),
        params,
        return_type: HirType::Unit,
        effective_return_type: HirType::Unit,
        body: HirBlock::new(body, sp()),
        span: sp(),
        ..Default::default()
    };
    let mut hir = HirProgram::new();
    hir.push_function(f);
    let ctx = Context::new();
    let m = compile_hir_to_module(&hir, &ctx, "t").expect("must compile");
    m.verify().expect("valid IR");
    m.ir_text()
}

/// `while (true) { }` carrying the unroll directive `directive`, as IR text.
fn while_with_directive_ir(directive: LoopUnrollDirective) -> String {
    let mut w = HirWhileStmt {
        condition: bool_lit(true),
        body: HirBlock::new(Vec::new(), sp()),
        bounds_prechecks: Vec::new(),
        meta: Default::default(),
    };
    w.meta.unroll_directive = directive;
    ir_of(vec![HirStmt::new(HirStmtKind::While(w), sp())], Vec::new())
}

/// `fn f(n : elem) { for i of lo..hi { } }` as IR text. The empty body keeps the
/// header and the latch the only shapes under test.
fn range_loop_ir(lo: HirExpr, hi: HirExpr, inclusive: bool, signedness: RangeSignedness) -> String {
    let elem = lo.ty.clone();
    let iterable = HirExpr::new(
        HirNodeId::new(0),
        sp(),
        HirType::Range(Box::new(elem.clone())),
        HirExprKind::RangeBinary(HirRangeBinary {
            inclusive,
            lo: Box::new(lo),
            hi: Box::new(hi),
            signedness,
        }),
    );
    let for_of = HirForOfStmt {
        pattern: HirForPattern::Identifier(LocalId::new(0)),
        iterable,
        body: HirBlock::new(Vec::new(), sp()),
        bounds_prechecks: Vec::new(),
        has_outer_continue: false,
        meta: Default::default(),
    };
    ir_of(
        vec![HirStmt::new(HirStmtKind::ForOf(for_of), sp())],
        vec![param(elem)],
    )
}

/// The unroll factors of `Boost` reach LLVM as `llvm.loop.unroll.count`, and the
/// rest of the directives map to the hints the metadata builder reads.
#[test]
fn test_directive_mapping_for_unroll_keeps_the_factor_and_disable() {
    let factor = NonZeroU32::new(4).expect("literal is non-zero");
    assert_eq!(
        vectorize_hint_from_directive(LoopUnrollDirective::Inherit),
        None
    );
    assert_eq!(
        vectorize_hint_from_directive(LoopUnrollDirective::Boost(factor)),
        Some(VectorizeHint::Unroll(4))
    );
    assert_eq!(
        vectorize_hint_from_directive(LoopUnrollDirective::Disable),
        Some(VectorizeHint::UnrollDisable)
    );
}

/// A source `@vectorize` hint passes through unchanged, and `NoVectorize` maps to
/// the disable hint rather than to an unroll.
#[test]
fn test_directive_mapping_for_vectorize_keeps_the_source_hint_and_disables_no_vectorize() {
    assert_eq!(
        vectorize_hint_from_directive(LoopUnrollDirective::Source(VectorizeHint::Width(8))),
        Some(VectorizeHint::Width(8))
    );
    assert_eq!(
        vectorize_hint_from_directive(LoopUnrollDirective::NoVectorize),
        Some(VectorizeHint::Disable)
    );
}

/// A `Boost` directive reaches the loop as its unroll count, and the node is the
/// distinct self-referential form LLVM reads loop properties from.
#[test]
fn test_while_boost_directive_attaches_the_unroll_count() {
    let factor = NonZeroU32::new(4).expect("literal is non-zero");
    let ir = while_with_directive_ir(LoopUnrollDirective::Boost(factor));
    assert!(
        ir.contains("\"llvm.loop.unroll.count\", i32 4"),
        "IR was:\n{ir}"
    );
    assert!(
        ir.contains("distinct !{"),
        "the loop node must be distinct and self-referential — IR was:\n{ir}"
    );
}

/// A loop with no directive gets no `!llvm.loop` attachment, so LLVM's own cost
/// model decides its vectorisation and unrolling.
#[test]
fn test_while_without_directive_attaches_no_loop_metadata() {
    let ir = while_with_directive_ir(LoopUnrollDirective::Inherit);
    assert!(
        !ir.contains("!llvm.loop !"),
        "an inherited directive must leave the loop unannotated — IR was:\n{ir}"
    );
}

/// `NoVectorize` pins the loop's vectorisation off with an explicit `i1 false`.
#[test]
fn test_while_no_vectorize_directive_disables_vectorisation() {
    let ir = while_with_directive_ir(LoopUnrollDirective::NoVectorize);
    assert!(
        ir.contains("\"llvm.loop.vectorize.enable\", i1 false"),
        "IR was:\n{ir}"
    );
}

/// `Disable` is the tag that forbids unrolling, and it must not disturb the
/// vectorisation the loop keeps.
#[test]
fn test_while_unroll_disable_directive_emits_the_disable_tag() {
    let ir = while_with_directive_ir(LoopUnrollDirective::Disable);
    assert!(ir.contains("\"llvm.loop.unroll.disable\""), "IR was:\n{ir}");
    assert!(
        !ir.contains("llvm.loop.vectorize.enable"),
        "an unroll-disable directive carries no vectorise property — IR was:\n{ir}"
    );
}

/// A source `@vectorize(width: 8)` pins both the enable flag and the lane count.
#[test]
fn test_while_source_width_directive_pins_enable_and_lane_count() {
    let ir = while_with_directive_ir(LoopUnrollDirective::Source(VectorizeHint::Width(8)));
    assert!(
        ir.contains("\"llvm.loop.vectorize.width\", i32 8"),
        "IR was:\n{ir}"
    );
    assert!(
        ir.contains("\"llvm.loop.vectorize.enable\", i1 true"),
        "IR was:\n{ir}"
    );
}

/// `!llvm.loop` is attached to exactly one branch, the back-edge to the header.
/// LLVM ignores loop metadata on any other terminator, so a misplaced attachment
/// silently has no effect.
#[test]
fn test_while_loop_metadata_attaches_to_the_back_edge_only() {
    let factor = NonZeroU32::new(4).expect("literal is non-zero");
    let ir = while_with_directive_ir(LoopUnrollDirective::Boost(factor));
    let attached: Vec<&str> = ir
        .lines()
        .filter(|line| line.contains("!llvm.loop !"))
        .collect();
    assert_eq!(attached.len(), 1, "IR was:\n{ir}");
    assert!(
        attached
            .first()
            .is_some_and(|line| line.contains("br label %while.header")),
        "the attachment must sit on the back-edge — IR was:\n{ir}"
    );
}

/// A `for (;;)` without a condition tests a constant `true`, so the body is
/// entered on every pass and only `break` leaves it.
#[test]
fn test_for_without_condition_branches_on_a_constant_true() {
    let for_stmt = HirForLoopStmt {
        init: None,
        condition: None,
        update: None,
        body: HirBlock::new(vec![HirStmt::new(HirStmtKind::Break, sp())], sp()),
        bounds_prechecks: Vec::new(),
        meta: Default::default(),
    };
    let ir = ir_of(
        vec![HirStmt::new(HirStmtKind::ForLoop(for_stmt), sp())],
        Vec::new(),
    );
    assert!(
        ir.contains("br i1 true, label %for.body, label %for.exit"),
        "IR was:\n{ir}"
    );
}

/// An exclusive unsigned range tests `i < hi` as an unsigned `ult`.
#[test]
fn test_range_header_exclusive_unsigned_compares_with_ult() {
    let ir = range_loop_ir(
        int_lit(0, HirType::I32),
        param_ref(HirType::I32),
        false,
        RangeSignedness::BothNonNeg,
    );
    assert!(ir.contains("loop.i.cmp = icmp ult i32"), "IR was:\n{ir}");
}

/// An inclusive range over a mixed-sign reading tests `i <= hi` as a signed
/// `sle`, so a negative start is compared as negative.
#[test]
fn test_range_header_inclusive_mixed_sign_compares_with_sle() {
    let ir = range_loop_ir(
        int_lit(-4, HirType::I32),
        param_ref(HirType::I32),
        true,
        RangeSignedness::MixedSigned,
    );
    assert!(ir.contains("loop.i.cmp = icmp sle i32"), "IR was:\n{ir}");
}

/// The counted induction is carried as a header φ, not an alloca, so the body
/// reads the counter as an SSA value.
#[test]
fn test_range_induction_is_a_header_phi() {
    let ir = range_loop_ir(
        int_lit(0, HirType::I32),
        param_ref(HirType::I32),
        false,
        RangeSignedness::BothNonNeg,
    );
    assert!(ir.contains("loop.i.load = phi i32"), "IR was:\n{ir}");
}

/// `for x of <non-range>` never reaches codegen: sema desugars every iterable but
/// a range, so one that leaks past it answers with a typed internal error.
#[test]
fn test_for_of_non_range_iterable_returns_internal_err() {
    let for_of = HirForOfStmt {
        pattern: HirForPattern::Identifier(LocalId::new(0)),
        iterable: int_lit(0, HirType::I32),
        body: HirBlock::new(Vec::new(), sp()),
        bounds_prechecks: Vec::new(),
        has_outer_continue: false,
        meta: Default::default(),
    };
    let f = HirFunction {
        name: "f".into(),
        return_type: HirType::Unit,
        effective_return_type: HirType::Unit,
        body: HirBlock::new(vec![HirStmt::new(HirStmtKind::ForOf(for_of), sp())], sp()),
        span: sp(),
        ..Default::default()
    };
    let mut hir = HirProgram::new();
    hir.push_function(f);
    let ctx = Context::new();
    let errs =
        compile_hir_to_module(&hir, &ctx, "t").expect_err("a non-range iterable must be refused");
    assert!(
        errs.iter()
            .any(|e| matches!(e, CodegenError::Internal { .. })),
        "{errs:?}"
    );
}

/// `do { } while (cond)` runs its body before the first test, so the preheader
/// enters `do.body` directly. The body's fall-through goes to the condition, a
/// `br label` naming `do.cond`, never to the body.
#[test]
fn test_do_while_preheader_enters_the_body_before_the_first_test() {
    let do_while = HirDoWhileStmt {
        body: HirBlock::new(Vec::new(), sp()),
        condition: bool_lit(false),
        meta: Default::default(),
    };
    let ir = ir_of(
        vec![HirStmt::new(HirStmtKind::DoWhile(do_while), sp())],
        Vec::new(),
    );
    assert!(ir.contains("br label %do.body"), "IR was:\n{ir}");
}

/// A `do`-loop's condition branches back to the body while true and leaves to
/// `do.exit` otherwise.
#[test]
fn test_do_while_condition_true_branches_back_to_the_body() {
    let do_while = HirDoWhileStmt {
        body: HirBlock::new(Vec::new(), sp()),
        condition: bool_lit(true),
        meta: Default::default(),
    };
    let ir = ir_of(
        vec![HirStmt::new(HirStmtKind::DoWhile(do_while), sp())],
        Vec::new(),
    );
    assert!(
        ir.contains("br i1 true, label %do.body, label %do.exit"),
        "IR was:\n{ir}"
    );
}

/// A `while` whose condition is a constant `false` takes its exit edge and never
/// enters the body.
#[test]
fn test_while_false_condition_branches_straight_to_the_exit() {
    let w = HirWhileStmt {
        condition: bool_lit(false),
        body: HirBlock::new(Vec::new(), sp()),
        bounds_prechecks: Vec::new(),
        meta: Default::default(),
    };
    let ir = ir_of(vec![HirStmt::new(HirStmtKind::While(w), sp())], Vec::new());
    assert!(
        ir.contains("br i1 false, label %while.body, label %while.exit"),
        "IR was:\n{ir}"
    );
}

/// `break` leaves the loop: `while.exit` is its target, and the body's only
/// unconditional branch.
#[test]
fn test_while_break_branches_to_the_exit_block() {
    let w = HirWhileStmt {
        condition: bool_lit(true),
        body: HirBlock::new(vec![HirStmt::new(HirStmtKind::Break, sp())], sp()),
        bounds_prechecks: Vec::new(),
        meta: Default::default(),
    };
    let ir = ir_of(vec![HirStmt::new(HirStmtKind::While(w), sp())], Vec::new());
    assert!(ir.contains("br label %while.exit"), "IR was:\n{ir}");
}

/// A `for` with an update expression gets its own block for the update, which
/// the back-edge runs before re-testing.
#[test]
fn test_for_loop_update_expression_gets_its_own_block() {
    let for_stmt = HirForLoopStmt {
        init: None,
        condition: Some(bool_lit(true)),
        update: Some(int_lit(1, HirType::I32)),
        body: HirBlock::new(Vec::new(), sp()),
        bounds_prechecks: Vec::new(),
        meta: Default::default(),
    };
    let ir = ir_of(
        vec![HirStmt::new(HirStmtKind::ForLoop(for_stmt), sp())],
        Vec::new(),
    );
    assert!(ir.contains("for.update:"), "IR was:\n{ir}");
}

/// A `for` without an update expression opens no update block.
#[test]
fn test_for_loop_without_update_opens_no_update_block() {
    let for_stmt = HirForLoopStmt {
        init: None,
        condition: Some(bool_lit(true)),
        update: None,
        body: HirBlock::new(Vec::new(), sp()),
        bounds_prechecks: Vec::new(),
        meta: Default::default(),
    };
    let ir = ir_of(
        vec![HirStmt::new(HirStmtKind::ForLoop(for_stmt), sp())],
        Vec::new(),
    );
    assert!(!ir.contains("for.update:"), "IR was:\n{ir}");
}

/// `continue` in a `for` with an update runs the update before the test, so it
/// branches to the update block rather than to the header.
#[test]
fn test_for_loop_continue_branches_to_the_update_block() {
    let for_stmt = HirForLoopStmt {
        init: None,
        condition: Some(bool_lit(true)),
        update: Some(int_lit(1, HirType::I32)),
        body: HirBlock::new(vec![HirStmt::new(HirStmtKind::Continue, sp())], sp()),
        bounds_prechecks: Vec::new(),
        meta: Default::default(),
    };
    let ir = ir_of(
        vec![HirStmt::new(HirStmtKind::ForLoop(for_stmt), sp())],
        Vec::new(),
    );
    assert!(ir.contains("br label %for.update"), "IR was:\n{ir}");
}

/// Each loop shape names its own header, body and exit; a `do` loop's header is
/// its condition block.
#[test]
fn test_labels_for_each_shape_names_its_own_blocks() {
    assert_eq!(
        LoopShape::While.block_labels(),
        (
            labels::LL_WHILE_HEADER,
            labels::LL_WHILE_BODY,
            labels::LL_WHILE_EXIT
        )
    );
    assert_eq!(
        LoopShape::DoWhile.block_labels(),
        (labels::LL_DO_COND, labels::LL_DO_BODY, labels::LL_DO_EXIT)
    );
    assert_eq!(
        LoopShape::For.block_labels(),
        (
            labels::LL_FOR_HEADER,
            labels::LL_FOR_BODY,
            labels::LL_FOR_EXIT
        )
    );
}
