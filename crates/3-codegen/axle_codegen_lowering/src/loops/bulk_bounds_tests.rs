//! Unit tests of the `bulk_bounds` module.

use axle_diagnostics::Span;
use axle_hir_core::ids::{HirNodeId, ParamId};
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{ArrayBulkMode, BulkBounds, HirLenSource, RangeSignedness};

use axle_hir::expr::{HirExpr, HirExprKind, HirRangeBinary};
use axle_hir::program::{HirFunction, HirParameter, HirProgram};
use axle_hir::stmt::{HirArrayCopyStmt, HirBlock, HirStmt, HirStmtKind};

use axle_codegen_llvm_kernel::ir::Context;

use crate::{compile_hir_to_module, labels};

/// Elements of the destination length the constant-length fixtures stamp.
const DST_LEN: u64 = 8;
/// Elements of the source length the constant-length fixtures stamp, shorter
/// than the destination so the two sides are told apart.
const SRC_LEN: u64 = 4;

/// Which buffers the copy reads and writes.
#[derive(Clone, Copy)]
enum Buffers {
    Distinct,
    TheSame,
}

fn param_ref(id: u32, ty: HirType) -> HirExpr {
    HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        ty,
        HirExprKind::Param(ParamId::new(id)),
    )
}

fn param(id: u32, name: &str, ty: HirType) -> HirParameter {
    HirParameter {
        id: ParamId::new(id),
        name: name.into(),
        ty,
        ..Default::default()
    }
}

fn heap_i32() -> HirType {
    HirType::HeapOwned(Box::new(HirType::I32))
}

fn checked(dst_len: HirLenSource, src_len: HirLenSource) -> BulkBounds {
    BulkBounds::Checked { dst_len, src_len }
}

/// `fn f(dst, src, lo : i64, hi : i64) { copy(dst[lo..hi] <- src[lo..hi]); }`
/// under the given bounds stamp. The range bounds are parameters, so no
/// compare over them folds.
fn copy_ir(bounds: BulkBounds, buffers: Buffers) -> String {
    let source_id = match buffers {
        Buffers::Distinct => 1,
        Buffers::TheSame => 0,
    };
    let copy = HirArrayCopyStmt {
        dst: param_ref(0, heap_i32()),
        src: param_ref(source_id, heap_i32()),
        elem_ty: HirType::I32,
        range: HirRangeBinary {
            inclusive: false,
            lo: Box::new(param_ref(2, HirType::I64)),
            hi: Box::new(param_ref(3, HirType::I64)),
            signedness: RangeSignedness::default(),
        },
        lower_mode: ArrayBulkMode::RuntimeIntrinsic,
        bounds,
    };
    let mut hir = HirProgram::new();
    hir.push_function(HirFunction {
        name: "f".into(),
        params: vec![
            param(0, "dst", heap_i32()),
            param(1, "src", heap_i32()),
            param(2, "lo", HirType::I64),
            param(3, "hi", HirType::I64),
        ],
        return_type: HirType::Unit,
        body: HirBlock::new(
            vec![HirStmt::new(HirStmtKind::ArrayCopy(copy), Span::dummy())],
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

/// The call instructions of `ir` that name `callee`.
fn calls_to<'a>(ir: &'a str, callee: &str) -> Vec<&'a str> {
    ir.lines()
        .filter(|l| l.contains(" call ") && l.contains(callee))
        .collect()
}

/// The offset of the first call to `callee`.
fn first_call_to(ir: &str, callee: &str) -> usize {
    ir.lines()
        .position(|l| l.contains(" call ") && l.contains(callee))
        .unwrap_or_else(|| panic!("no call to {callee} — IR:\n{ir}"))
}

/// Instructions defining a value whose name starts with `%name`, and whose
/// text contains `needle`.
fn defined_with<'a>(ir: &'a str, name: &str, needle: &str) -> Vec<&'a str> {
    let prefix = format!("%{name}");
    ir.lines()
        .filter(|l| l.trim_start().starts_with(&prefix) && l.contains(needle))
        .collect()
}

/// Both lengths come from headers: each is read, and one check guards the
/// copy.
#[test]
fn test_trap_outside_header_lengths_on_both_sides_emit_one_check_and_two_loads() {
    let ir = copy_ir(
        checked(HirLenSource::Header, HirLenSource::Header),
        Buffers::Distinct,
    );
    assert_eq!(calls_to(&ir, "@axle_panic_oob").len(), 1, "IR was:\n{ir}");
    assert_eq!(
        defined_with(&ir, labels::LL_IDX_LEN_LOAD, "= load i64").len(),
        2,
        "each side reads its own length — IR was:\n{ir}",
    );
    assert_eq!(calls_to(&ir, "llvm.memcpy").len(), 1, "IR was:\n{ir}");
}

/// A range sema proved inside both buffers owes no check.
#[test]
fn test_trap_outside_proven_range_emits_no_check() {
    let ir = copy_ir(BulkBounds::Proven, Buffers::Distinct);
    assert!(
        calls_to(&ir, "@axle_panic_oob").is_empty(),
        "a proven range must not trap — IR was:\n{ir}",
    );
    assert!(
        !ir.contains(labels::LL_BULK_SHORTER),
        "a proven range must not compute a shorter length — IR was:\n{ir}",
    );
    assert_eq!(calls_to(&ir, "llvm.memcpy").len(), 1, "IR was:\n{ir}");
}

/// With neither length known there is nothing to compare against: no check,
/// no length read, and the copy still happens.
#[test]
fn test_trap_outside_both_lengths_unknown_emits_nothing() {
    let ir = copy_ir(
        checked(HirLenSource::Unknown, HirLenSource::Unknown),
        Buffers::Distinct,
    );
    assert!(
        calls_to(&ir, "@axle_panic_oob").is_empty(),
        "no length, no check — IR was:\n{ir}",
    );
    assert!(
        !ir.contains(labels::LL_IDX_LEN_GEP),
        "no length source must be read — IR was:\n{ir}",
    );
    assert_eq!(calls_to(&ir, "llvm.memcpy").len(), 1, "IR was:\n{ir}");
}

/// An unknown destination takes the source's length: both room tests read
/// the one known bound, and no header is read for the side that has none.
#[test]
fn test_trap_outside_unknown_destination_is_tested_against_the_source_length() {
    let ir = copy_ir(
        checked(HirLenSource::Unknown, HirLenSource::Const(DST_LEN)),
        Buffers::Distinct,
    );
    assert_eq!(calls_to(&ir, "@axle_panic_oob").len(), 1, "IR was:\n{ir}");
    assert_eq!(
        defined_with(&ir, labels::LL_SUB, &format!("sub i64 {DST_LEN}, ")).len(),
        2,
        "both room tests must read the known length — IR was:\n{ir}",
    );
    assert!(
        !ir.contains(labels::LL_IDX_LEN_GEP),
        "no header is read — IR was:\n{ir}",
    );
}

/// The mirror: an unknown source takes the destination's length.
#[test]
fn test_trap_outside_unknown_source_is_tested_against_the_destination_length() {
    let ir = copy_ir(
        checked(HirLenSource::Const(DST_LEN), HirLenSource::Unknown),
        Buffers::Distinct,
    );
    assert_eq!(calls_to(&ir, "@axle_panic_oob").len(), 1, "IR was:\n{ir}");
    assert_eq!(
        defined_with(&ir, labels::LL_SUB, &format!("sub i64 {DST_LEN}, ")).len(),
        2,
        "both room tests must read the known length — IR was:\n{ir}",
    );
}

/// Each side's room is its own length minus the start: the destination's
/// against its length and the source's against its own.
#[test]
fn test_trap_outside_constant_lengths_each_side_measures_its_own_room() {
    let ir = copy_ir(
        checked(HirLenSource::Const(DST_LEN), HirLenSource::Const(SRC_LEN)),
        Buffers::Distinct,
    );
    assert_eq!(
        defined_with(&ir, labels::LL_SUB, &format!("sub i64 {DST_LEN}, ")).len(),
        1,
        "the destination room is its length minus the start — IR was:\n{ir}",
    );
    assert_eq!(
        defined_with(&ir, labels::LL_SUB, &format!("sub i64 {SRC_LEN}, ")).len(),
        1,
        "the source room is its length minus the start — IR was:\n{ir}",
    );
}

/// The trap fires for a copy that moves something and starts below zero or
/// runs past either side: four signed `>` tests (copies, past destination,
/// past source, start past the shorter) and one signed `<` (negative start),
/// joined by three `or`s and one `and`.
#[test]
fn test_trap_outside_condition_is_a_copy_that_starts_below_zero_or_runs_past_a_side() {
    let ir = copy_ir(
        checked(HirLenSource::Header, HirLenSource::Header),
        Buffers::Distinct,
    );
    let compares = defined_with(&ir, labels::LL_IDX_BOUNDS_CMP, "= icmp ");
    assert_eq!(compares.len(), 5, "IR was:\n{ir}");
    assert_eq!(
        compares.iter().filter(|l| l.contains("icmp sgt")).count(),
        4,
        "IR was:\n{ir}",
    );
    assert_eq!(
        compares.iter().filter(|l| l.contains("icmp slt")).count(),
        1,
        "IR was:\n{ir}",
    );
    assert_eq!(
        defined_with(&ir, labels::LL_OR, "= or i1").len(),
        3,
        "IR was:\n{ir}"
    );
    assert_eq!(
        defined_with(&ir, labels::LL_AND, "= and i1").len(),
        1,
        "IR was:\n{ir}"
    );
}

/// The report names the index the loop would have stopped at against the
/// shorter length: the abort call carries the selected index, then the length.
#[test]
fn test_trap_outside_reports_the_selected_index_against_the_shorter_length() {
    let ir = copy_ir(
        checked(HirLenSource::Header, HirLenSource::Header),
        Buffers::Distinct,
    );
    let abort = calls_to(&ir, "@axle_panic_oob");
    assert_eq!(abort.len(), 1, "IR was:\n{ir}");
    assert!(
        abort[0].contains(&format!(
            "i64 %{}, i64 %{}",
            labels::LL_BULK_REPORTED,
            labels::LL_BULK_SHORTER
        )),
        "the abort reports the selected index then the shorter length — line: {}",
        abort[0],
    );
    let reported = defined_with(&ir, labels::LL_BULK_REPORTED, "= select i1 ");
    assert_eq!(reported.len(), 1, "IR was:\n{ir}");
}

/// The check stops the program before the copy runs.
#[test]
fn test_trap_outside_check_precedes_the_copy() {
    let ir = copy_ir(
        checked(HirLenSource::Header, HirLenSource::Header),
        Buffers::Distinct,
    );
    assert!(
        first_call_to(&ir, "@axle_panic_oob") < first_call_to(&ir, "llvm.memcpy"),
        "the trap must precede the copy — IR was:\n{ir}",
    );
}

/// A copy onto its own buffer moves nothing, yet an out-of-range span still
/// stops the program: the check is emitted and the memcpy is not.
#[test]
fn test_trap_outside_same_buffer_copy_still_checks_but_moves_no_bytes() {
    let ir = copy_ir(
        checked(HirLenSource::Header, HirLenSource::Header),
        Buffers::TheSame,
    );
    assert_eq!(calls_to(&ir, "@axle_panic_oob").len(), 1, "IR was:\n{ir}");
    assert!(
        calls_to(&ir, "llvm.memcpy").is_empty(),
        "a self-copy must not emit an overlapping memcpy — IR was:\n{ir}",
    );
}
