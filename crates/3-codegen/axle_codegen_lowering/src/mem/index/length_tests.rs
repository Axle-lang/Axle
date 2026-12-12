//! Unit tests of the `length` module.

use axle_common::limits::{ARRAY_CAP_OFFSET, ARRAY_LEN_OFFSET};
use axle_common::IntBits;
use axle_diagnostics::Span;
use axle_hir_core::ids::{HirNodeId, ParamId};
use axle_hir_core::ty::{ArraySize, HirType};
use axle_hir_core::verdict::HirLenSource;

use axle_hir::expr::{HirArrayLen, HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirParameter, HirProgram};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir_exports::StdlibMetadata;

use axle_codegen_llvm_kernel::calls::FnParams;
use axle_codegen_llvm_kernel::compare::{IntCmp, OrderRel};
use axle_codegen_llvm_kernel::downcast;
use axle_codegen_llvm_kernel::ir::{Context, Int, Value};

use super::{load_dynamic_array_len, stamped_array_len};
use crate::error::{msg, CodegenError};
use crate::labels;
use crate::mem::{emit_bounds_trap, IndexGuard};
use crate::test_support::defining_line;
use crate::{compile_hir_to_module, CodegenOptions, ProgramCodegen};

/// A constant element count the stamped-length fixtures hand back.
const STAMPED_LEN: u64 = 12;
/// An index the in-range fold fixture accesses, and the length it is
/// compared against.
const FOLDED_INDEX: i128 = 1;
const FOLDED_LEN: i128 = 4;

/// A bare `ProgramCodegen` with the builder positioned in the entry block of a
/// fresh `void()` function, ready to emit.
fn cg_with_entry<'ctx, 'hir>(
    context: &'ctx Context,
    hir: &'hir HirProgram,
) -> ProgramCodegen<'ctx, 'hir> {
    let cg = ProgramCodegen::new_with_opts(
        context,
        "length_test",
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

/// A non-constant `i64`, so no compare or arithmetic over it folds.
fn dynamic_i64<'ctx>(cg: &mut ProgramCodegen<'ctx, '_>, name: &str) -> Int<'ctx> {
    let i64_ty = cg.types().int(IntBits::B64);
    let slot = cg
        .ir()
        .alloca_in_entry(i64_ty, &format!("{name}.slot"))
        .expect("alloca");
    let loaded: Value<'ctx> = cg.ir().load(i64_ty, slot, name).expect("load").into();
    downcast::expect_int(loaded, "a loaded i64 is an integer").expect("an i64 load is an Int")
}

/// The call instructions of `ir` that name `callee`.
fn calls_to<'a>(ir: &'a str, callee: &str) -> Vec<&'a str> {
    ir.lines()
        .filter(|l| l.contains(" call ") && l.contains(callee))
        .collect()
}

/// The IR of a probe whose body loads the dynamic length of a fresh buffer
/// pointer, under a program the caller may have stamped.
fn length_load_ir(hir: &HirProgram) -> String {
    let context = Context::new();
    let mut cg = cg_with_entry(&context, hir);
    let ptr_slot = cg
        .ir()
        .alloca_in_entry(cg.types().int(IntBits::B64), "buffer")
        .expect("alloca");
    let _len = load_dynamic_array_len(&mut cg, ptr_slot).expect("the length load lowers");
    cg.mcg.module.ir_text()
}

fn literal_receiver() -> HirExpr {
    HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::IntLiteral(0),
    )
}

/// `fn f(arr : i32[]) : i64 { return arr.length; }` with the stamped source.
fn array_len_program(len_source: HirLenSource) -> HirProgram {
    let arr_ty = HirType::Array {
        elem: Box::new(HirType::I32),
        size: ArraySize::Dynamic,
    };
    let receiver = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        arr_ty.clone(),
        HirExprKind::Param(ParamId::new(0)),
    );
    let len = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I64,
        HirExprKind::ArrayLen(HirArrayLen {
            receiver: Box::new(receiver),
            len_source,
        }),
    );
    let mut hir = HirProgram::new();
    hir.push_function(HirFunction {
        name: "f".into(),
        params: vec![HirParameter {
            id: ParamId::new(0),
            name: "arr".into(),
            ty: arr_ty,
            ..Default::default()
        }],
        return_type: HirType::I64,
        body: HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Return(Some(len)), Span::dummy())],
            Span::dummy(),
        ),
        span: Span::dummy(),
        ..Default::default()
    });
    hir
}

/// The length slot sits `ARRAY_LEN_OFFSET` bytes before the user pointer; the
/// capacity word next to it is a different count.
#[test]
fn test_load_dynamic_array_len_addresses_the_length_word_and_not_the_capacity() {
    let ir = length_load_ir(&HirProgram::default());
    let gep = defining_line(&ir, labels::LL_IDX_LEN_GEP);
    assert!(
        gep.contains(&ARRAY_LEN_OFFSET.to_string()),
        "the GEP must reach the length word — line: {gep}",
    );
    assert!(
        !gep.contains(&ARRAY_CAP_OFFSET.to_string()),
        "the GEP must not reach the capacity word — line: {gep}",
    );
}

/// The header is written after the allocator hands the block back, so no
/// program may claim its length load invariant: LLVM would forward the
/// allocator's zero over the header stores. The non-negative range is a
/// property of the representation and stays.
#[test]
fn test_load_dynamic_array_len_never_claims_invariance() {
    let ir = length_load_ir(&HirProgram::default());
    let load = defining_line(&ir, labels::LL_IDX_LEN_LOAD);
    assert!(
        !load.contains("!invariant.load"),
        "a header written after allocation is not invariant — line: {load}",
    );
    assert!(
        load.contains("!range"),
        "the non-negative range is a property of the representation — line: {load}",
    );
}

/// A count is never negative and never reaches `i64::MAX`: the range node
/// carries exactly that half-open interval.
#[test]
fn test_load_dynamic_array_len_range_spans_zero_to_the_largest_count() {
    let ir = length_load_ir(&HirProgram::default());
    let interval = format!("i64 0, i64 {}", i64::MAX);
    assert!(
        ir.contains(&interval),
        "the length load must be bounded to [0, i64::MAX) — IR:\n{ir}",
    );
}

/// A constant stamp answers the count itself and reads no header.
#[test]
fn test_stamped_array_len_const_source_is_the_stamped_count_without_a_load() {
    let hir = HirProgram::default();
    let context = Context::new();
    let mut cg = cg_with_entry(&context, &hir);
    let len = stamped_array_len(
        &mut cg,
        &literal_receiver(),
        HirLenSource::Const(STAMPED_LEN),
    )
    .expect("a constant source lowers");
    assert_eq!(len.zero_extended(), Some(STAMPED_LEN));
    assert!(
        !cg.mcg.module.ir_text().contains(labels::LL_IDX_LEN_GEP),
        "a constant source must not address the header",
    );
}

/// An empty array is a count of zero, not an absent length.
#[test]
fn test_stamped_array_len_const_zero_is_a_zero_count() {
    let hir = HirProgram::default();
    let context = Context::new();
    let mut cg = cg_with_entry(&context, &hir);
    let len = stamped_array_len(&mut cg, &literal_receiver(), HirLenSource::Const(0))
        .expect("a zero count lowers");
    assert_eq!(len.zero_extended(), Some(0));
}

/// An unstamped source is the stamp and the hoist gate disagreeing: a typed
/// internal error, and no header load guessed in its place.
#[test]
fn test_stamped_array_len_unknown_source_is_refused_without_emitting_a_load() {
    let hir = HirProgram::default();
    let context = Context::new();
    let mut cg = cg_with_entry(&context, &hir);
    let result = stamped_array_len(&mut cg, &literal_receiver(), HirLenSource::Unknown);
    let Err(error) = result else {
        panic!("an unstamped length source must be refused");
    };
    assert!(
        matches!(
            &error,
            CodegenError::Internal { message } if message == msg::HOISTED_PRECHECK_LENGTH_UNSTAMPED
        ),
        "expected the unstamped-length refusal, got: {error:?}",
    );
    assert!(
        !cg.mcg.module.ir_text().contains(labels::LL_IDX_LEN_GEP),
        "a refused source must not read the header",
    );
}

/// `arr.length` with no stamp falls back to the header word: reading a length
/// is not the same risk as trusting one for a guard.
#[test]
fn test_array_len_unknown_source_falls_back_to_the_header_word() {
    let ctx = Context::new();
    let hir = array_len_program(HirLenSource::Unknown);
    let module = compile_hir_to_module(&hir, &ctx, "t").expect("the program compiles");
    module.verify().expect("the emitted IR verifies");
    let ir = module.ir_text();
    assert!(
        ir.contains(labels::LL_IDX_LEN_GEP),
        "an unstamped `.length` reads the header — IR:\n{ir}",
    );
}

/// The guard compares unsigned, index first and length second: a negative
/// index is a huge value past the length, and the abort reports both in that
/// order.
#[test]
fn test_emit_bounds_trap_index_guard_compares_unsigned_and_reports_index_then_length() {
    let hir = HirProgram::default();
    let context = Context::new();
    let mut cg = cg_with_entry(&context, &hir);
    let index = dynamic_i64(&mut cg, "index.v");
    let len = dynamic_i64(&mut cg, "length.v");
    let _proof =
        emit_bounds_trap(&mut cg, IndexGuard::Index { index, len }).expect("the guard lowers");
    let ir = cg.mcg.module.ir_text();
    let compare = defining_line(&ir, labels::LL_IDX_BOUNDS_CMP);
    assert!(
        compare.contains("icmp uge i64 %index.v, %length.v"),
        "the guard must test index >= length unsigned — line: {compare}",
    );
    let aborts = calls_to(&ir, "@axle_panic_oob");
    assert_eq!(aborts.len(), 1, "one abort call — IR:\n{ir}");
    assert!(
        aborts[0].contains("i64 %index.v, i64 %length.v"),
        "the abort reports the index and then the length — line: {}",
        aborts[0],
    );
}

/// The abort path is cold: the guard's branch carries a branch-weight profile.
#[test]
fn test_emit_bounds_trap_index_guard_branch_carries_a_cold_profile() {
    let hir = HirProgram::default();
    let context = Context::new();
    let mut cg = cg_with_entry(&context, &hir);
    let index = dynamic_i64(&mut cg, "index.v");
    let len = dynamic_i64(&mut cg, "length.v");
    let _proof =
        emit_bounds_trap(&mut cg, IndexGuard::Index { index, len }).expect("the guard lowers");
    let ir = cg.mcg.module.ir_text();
    let branch = ir
        .lines()
        .find(|l| l.contains("br i1") && l.contains(labels::LL_IDX_BOUNDS_CMP))
        .unwrap_or_else(|| panic!("the guard branches on its compare — IR:\n{ir}"));
    assert!(
        branch.contains("!prof"),
        "the abort edge must carry a profile — line: {branch}",
    );
}

/// A caller-computed fault condition is branched on as given: the guard
/// emits no index compare of its own, and still reports index then length.
#[test]
fn test_emit_bounds_trap_condition_guard_branches_on_the_callers_condition() {
    let hir = HirProgram::default();
    let context = Context::new();
    let mut cg = cg_with_entry(&context, &hir);
    let index = dynamic_i64(&mut cg, "index.v");
    let len = dynamic_i64(&mut cg, "length.v");
    let bad = cg
        .ir()
        .int_compare(IntCmp::signed(OrderRel::Lt), index, len, "caller.bad")
        .expect("compare");
    let _proof = emit_bounds_trap(&mut cg, IndexGuard::Condition { bad, index, len })
        .expect("the guard lowers");
    let ir = cg.mcg.module.ir_text();
    assert!(
        ir.contains("br i1 %caller.bad"),
        "the branch must test the caller's condition — IR:\n{ir}",
    );
    assert!(
        !ir.contains("icmp uge"),
        "a condition guard must not add an index compare — IR:\n{ir}",
    );
    let aborts = calls_to(&ir, "@axle_panic_oob");
    assert_eq!(aborts.len(), 1, "one abort call — IR:\n{ir}");
    assert!(
        aborts[0].contains("i64 %index.v, i64 %length.v"),
        "the abort reports the index and then the length — line: {}",
        aborts[0],
    );
}

/// An index the compare proves in range at assembly time needs no branch and
/// no abort call: the guard folds away and the proof still stands.
#[test]
fn test_emit_bounds_trap_constant_in_range_index_emits_no_branch_and_no_abort() {
    let hir = HirProgram::default();
    let context = Context::new();
    let mut cg = cg_with_entry(&context, &hir);
    let i64_ty = cg.types().int(IntBits::B64);
    let index = cg
        .ir()
        .const_exact(i64_ty, FOLDED_INDEX)
        .expect("constant index");
    let len = cg
        .ir()
        .const_exact(i64_ty, FOLDED_LEN)
        .expect("constant length");
    let _proof =
        emit_bounds_trap(&mut cg, IndexGuard::Index { index, len }).expect("the guard lowers");
    let ir = cg.mcg.module.ir_text();
    assert!(
        !ir.contains("br i1"),
        "a folded guard must emit no branch — IR:\n{ir}",
    );
    assert!(
        calls_to(&ir, "@axle_panic_oob").is_empty(),
        "a folded guard must emit no abort call — IR:\n{ir}",
    );
}
