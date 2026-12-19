//! Unit tests of the `array_alloc_guards` module.

use axle_common::{abi, DataInit, IntBits};
use axle_diagnostics::Span;
use axle_hir_core::ids::{HirNodeId, ParamId};
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{ArrayCountCheck, ArrayCountProof, CountCeiling, HirAllocStrategy};

use axle_hir::expr::{HirExpr, HirExprKind, HirNewArray};
use axle_hir::program::{HirFunction, HirParameter, HirProgram};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir_exports::StdlibMetadata;

use axle_codegen_llvm_kernel::calls::FnParams;
use axle_codegen_llvm_kernel::downcast;
use axle_codegen_llvm_kernel::ir::{Context, Int, Value};

use super::emit_count_guard;
use crate::labels;
use crate::test_support::defining_line;
use crate::{compile_hir_to_module, CodegenOptions, ProgramCodegen};

/// A literal element count the constant-count fixtures allocate.
const LITERAL_COUNT: i128 = 5;

/// A bare `ProgramCodegen` with the builder positioned in the entry block of a
/// fresh `void()` function, ready to emit.
fn cg_with_entry<'ctx, 'hir>(
    context: &'ctx Context,
    hir: &'hir HirProgram,
) -> ProgramCodegen<'ctx, 'hir> {
    let cg = ProgramCodegen::new_with_opts(
        context,
        "guards_test",
        StdlibMetadata::empty(),
        hir,
        CodegenOptions::default(),
    )
    .expect("ProgramCodegen::new_with_opts must succeed");
    let f = cg.mcg.module.declare_function(
        "probe",
        FnParams::new().fn_type_void(context.types()),
        None,
    );
    let entry = cg.ir().append_in(f, "entry");
    cg.ir().position(entry);
    cg
}

/// A non-constant `i64`, so the count compare over it never folds.
fn dynamic_i64<'ctx>(cg: &mut ProgramCodegen<'ctx, '_>, name: &str) -> Int<'ctx> {
    let i64_ty = cg.types().int(IntBits::B64);
    let slot = cg
        .ir()
        .alloca_in_entry(i64_ty, &format!("{name}.slot"))
        .expect("alloca");
    let loaded: Value<'ctx> = cg.ir().load(i64_ty, slot, name).expect("load").into();
    downcast::expect_int(loaded, "a loaded i64 is an integer").expect("an i64 load is an Int")
}

/// The count a guard probe is handed.
#[derive(Clone, Copy)]
enum CountOperand {
    /// Read from memory, so no compare over it folds.
    Runtime,
    /// A literal the compare folds over.
    Literal(i128),
}

/// The IR of a probe that runs the count guard over `operand`.
fn count_guard_ir(operand: CountOperand) -> String {
    let hir = HirProgram::default();
    let context = Context::new();
    let mut cg = cg_with_entry(&context, &hir);
    let count = match operand {
        CountOperand::Runtime => dynamic_i64(&mut cg, "count.v"),
        CountOperand::Literal(value) => {
            let i64_ty = cg.types().int(IntBits::B64);
            cg.ir().const_exact(i64_ty, value).expect("constant count")
        }
    };
    emit_count_guard(&mut cg, count).expect("the guard lowers");
    cg.mcg.module.ir_text()
}

/// The offset of the first line of `ir` satisfying `matches`.
fn first_line_where(ir: &str, matches: impl Fn(&str) -> bool) -> usize {
    ir.lines()
        .position(matches)
        .unwrap_or_else(|| panic!("no line matches — IR:\n{ir}"))
}

fn is_call_to(line: &str, callee: &str) -> bool {
    line.contains(" call ") && line.contains(callee)
}

/// `fn mk(n : i32) : own<i32> { return new i32[count]; }` with the stamps
/// sema would have left, compiled to IR text.
fn new_array_ir(count: HirExpr, check: ArrayCountCheck, strategy: HirAllocStrategy) -> String {
    new_array_ir_with_ceiling(count, check, strategy, CountCeiling::Unproven)
}

/// [`new_array_ir`] with the ceiling sema proved for the count.
fn new_array_ir_with_ceiling(
    count: HirExpr,
    check: ArrayCountCheck,
    strategy: HirAllocStrategy,
    count_ceiling: CountCeiling,
) -> String {
    let new_array = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::HeapOwned(Box::new(HirType::I32)),
        HirExprKind::NewArray(HirNewArray {
            elem: HirType::I32,
            count: Box::new(count),
            strategy,
            count_proof: Box::new(ArrayCountProof {
                check,
                ceiling: count_ceiling,
            }),
            data_init: DataInit::Unzeroed,
            supersedes: None,
            confinement: Default::default(),
        }),
    );
    let mut hir = HirProgram::new();
    hir.push_function(HirFunction {
        name: "mk".into(),
        params: vec![HirParameter {
            id: ParamId::new(0),
            name: "n".into(),
            ty: HirType::I32,
            ..Default::default()
        }],
        return_type: HirType::HeapOwned(Box::new(HirType::I32)),
        body: HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Return(Some(new_array)),
                Span::dummy(),
            )],
            Span::dummy(),
        ),
        span: Span::dummy(),
        ..Default::default()
    });
    let ctx = Context::new();
    let module = compile_hir_to_module(&hir, &ctx, "t").expect("the program compiles");
    module.verify().expect("the emitted IR verifies");
    module.ir_text()
}

fn runtime_count() -> HirExpr {
    HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::Param(ParamId::new(0)),
    )
}

fn literal_count() -> HirExpr {
    HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::IntLiteral(LITERAL_COUNT),
    )
}

/// Only a count below zero traps: the test is a signed `<` against zero, so a
/// zero count stays a valid empty allocation.
#[test]
fn test_emit_count_guard_tests_signed_less_than_zero() {
    let ir = count_guard_ir(CountOperand::Runtime);
    let compare = defining_line(&ir, labels::LL_ARR_SIZE_CMP);
    assert!(
        compare.contains("icmp slt i64 %count.v, 0"),
        "the guard must test count < 0 signed — line: {compare}",
    );
}

/// The abort block names the negative-count message and calls the runtime
/// abort; execution continues in the ok block.
#[test]
fn test_emit_count_guard_aborts_with_the_negative_count_message() {
    let ir = count_guard_ir(CountOperand::Runtime);
    assert!(
        ir.contains(&format!("{}:", labels::LL_ARR_SIZE_PANIC)),
        "the abort block must exist — IR:\n{ir}",
    );
    assert!(
        ir.contains(&format!("{}:", labels::LL_ARR_SIZE_OK)),
        "the continuation block must exist — IR:\n{ir}",
    );
    assert!(
        ir.contains(abi::ARRAY_ALLOC_COUNT_NEGATIVE_MSG),
        "the abort must carry its own message — IR:\n{ir}",
    );
    assert!(
        ir.lines().any(|l| is_call_to(l, abi::symbol::PANIC_MSG)),
        "the abort block must call the runtime abort — IR:\n{ir}",
    );
}

/// The abort edge is cold: the guard's branch carries a branch-weight profile.
#[test]
fn test_emit_count_guard_branch_carries_a_cold_profile() {
    let ir = count_guard_ir(CountOperand::Runtime);
    let branch = ir
        .lines()
        .find(|l| l.contains("br i1") && l.contains(labels::LL_ARR_SIZE_CMP))
        .unwrap_or_else(|| panic!("the guard branches on its compare — IR:\n{ir}"));
    assert!(
        branch.contains("!prof"),
        "the abort edge must carry a profile — line: {branch}",
    );
}

/// A zero literal is a valid empty allocation: the compare folds and no guard
/// is emitted.
#[test]
fn test_emit_count_guard_zero_literal_count_is_accepted_without_a_guard() {
    let ir = count_guard_ir(CountOperand::Literal(0));
    assert!(
        !ir.contains(labels::LL_ARR_SIZE_PANIC),
        "a zero count must not branch to the abort — IR:\n{ir}",
    );
}

/// A runtime count is checked **before** the allocator is asked for memory.
#[test]
fn test_new_array_runtime_count_is_checked_before_the_allocator_call() {
    let ir = new_array_ir(
        runtime_count(),
        ArrayCountCheck::RequireNonNegative,
        HirAllocStrategy::LibcUnzeroed,
    );
    let guard = first_line_where(&ir, |l| {
        l.trim_start()
            .starts_with(&format!("%{} = icmp", labels::LL_ARR_SIZE_CMP))
    });
    let allocation = first_line_where(&ir, |l| is_call_to(l, "@malloc"));
    assert!(
        guard < allocation,
        "the count check must precede the allocation — IR:\n{ir}",
    );
}

/// A count sema proved non-negative carries no runtime check and no message
/// for it.
#[test]
fn test_new_array_proven_count_emits_no_negative_count_guard() {
    let ir = new_array_ir(
        literal_count(),
        ArrayCountCheck::None,
        HirAllocStrategy::LibcUnzeroed,
    );
    assert!(
        !ir.contains(labels::LL_ARR_SIZE_CMP),
        "a proven count must not be re-checked — IR:\n{ir}",
    );
    assert!(
        !ir.contains(abi::ARRAY_ALLOC_COUNT_NEGATIVE_MSG),
        "a proven count must not bake the negative-count message — IR:\n{ir}",
    );
}

/// The allocator's answer is tested for null before the header is written
/// through it: nothing stands between the request and the check.
#[test]
fn test_new_array_allocation_is_null_checked_before_the_header_write() {
    let ir = new_array_ir(
        literal_count(),
        ArrayCountCheck::None,
        HirAllocStrategy::LibcUnzeroed,
    );
    let allocation = first_line_where(&ir, |l| is_call_to(l, "@malloc"));
    let null_test = first_line_where(&ir, |l| {
        l.trim_start()
            .starts_with(&format!("%{} = icmp eq ptr", labels::LL_ARR_ALLOC_NULL))
    });
    let header_write = first_line_where(&ir, |l| l.trim_start().starts_with("%arr.hdr.cap.gep = "));
    assert!(allocation < null_test, "IR was:\n{ir}");
    assert!(
        null_test < header_write,
        "the null check must precede the header write — IR:\n{ir}",
    );
}

/// A refused allocation aborts with the out-of-memory message, in its own
/// block, away from the message of the count guard.
#[test]
fn test_new_array_refused_allocation_aborts_with_the_out_of_memory_message() {
    let ir = new_array_ir(
        literal_count(),
        ArrayCountCheck::None,
        HirAllocStrategy::LibcUnzeroed,
    );
    assert!(
        ir.contains(abi::ARRAY_ALLOC_OUT_OF_MEMORY_MSG),
        "the refusal must carry its message — IR:\n{ir}",
    );
    assert!(
        ir.contains(&format!("{}:", labels::LL_ARR_ALLOC_NULL_PANIC)),
        "the abort block must exist — IR:\n{ir}",
    );
    assert!(
        ir.contains(&format!("{}:", labels::LL_ARR_ALLOC_NULL_OK)),
        "the continuation block must exist — IR:\n{ir}",
    );
}

/// The huge tier is no exception: its null answer is tested before the header
/// is written too.
#[test]
fn test_new_array_huge_tier_allocation_is_null_checked() {
    let ir = new_array_ir(
        literal_count(),
        ArrayCountCheck::None,
        HirAllocStrategy::HugeUnzeroed,
    );
    let allocation = first_line_where(&ir, |l| is_call_to(l, abi::symbol::HUGE_ALLOC));
    let null_test = first_line_where(&ir, |l| {
        l.trim_start()
            .starts_with(&format!("%{} = icmp eq ptr", labels::LL_ARR_ALLOC_NULL))
    });
    assert!(
        allocation < null_test,
        "the huge allocation must be null-checked after the call — IR:\n{ir}",
    );
}

/// The `count × sizeof` product keeps its overflow trap when sema proved no
/// ceiling, whatever the sign guard says.
#[test]
fn test_new_array_unproven_ceiling_keeps_the_size_overflow_trap() {
    let ir = new_array_ir_with_ceiling(
        runtime_count(),
        ArrayCountCheck::None,
        HirAllocStrategy::LibcUnzeroed,
        CountCeiling::Unproven,
    );
    assert!(
        ir.contains(labels::LL_UMUL_OVF_I64),
        "an unbounded count must keep the checked product — IR:\n{ir}",
    );
}

/// A ceiling whose product fits discharges the trap, and the sign guard is a
/// separate question that stays when unproven.
#[test]
fn test_new_array_proven_ceiling_drops_the_size_overflow_trap_but_not_the_sign_guard() {
    const SMALL_CEILING: u64 = 1000;
    let ir = new_array_ir_with_ceiling(
        runtime_count(),
        ArrayCountCheck::RequireNonNegative,
        HirAllocStrategy::LibcUnzeroed,
        CountCeiling::AtMost(SMALL_CEILING),
    );
    assert!(
        !ir.contains(labels::LL_UMUL_OVF_I64),
        "a bounded count needs no checked product — IR:\n{ir}",
    );
    assert!(
        ir.contains(labels::LL_ARR_SIZE_CMP),
        "the ceiling must not discharge the sign guard — IR:\n{ir}",
    );
}
