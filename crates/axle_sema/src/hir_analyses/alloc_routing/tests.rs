//! Unit tests for the alloc-routing classifier. The decisions
//! mirror the historic codegen waterfall — these fixtures pin the
//! mapping so future refactors notice a divergence.

use super::strategy::{decide_array_repeat, decide_malloc_array};
use axle_common::limits::STACK_ALLOC_BYTES_MAX;
use axle_diagnostics::Span;
use axle_hir::{
    HirAllocStrategy, HirExpr, HirExprKind, HirMallocArray, HirNodeId, HirType, MallocRuntimeCheck,
};

fn lit_int(v: i64, ty: HirType) -> HirExpr {
    HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        ty,
        HirExprKind::IntLiteral(v),
    )
}

fn lit_bool(v: bool) -> HirExpr {
    HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::Bool,
        HirExprKind::BoolLiteral(v),
    )
}

#[test]
fn small_zero_fill_routes_stack_alloca() {
    let value = lit_int(0, HirType::I32);
    let count = lit_int(8, HirType::I64);
    assert_eq!(
        decide_array_repeat(&value, &count, false),
        HirAllocStrategy::StackAlloca
    );
}

#[test]
fn small_byte_replicable_nonzero_routes_stack_alloca() {
    // i32[4](-1) → bytes 0xFF.0xFF.0xFF.0xFF → byte-replicable.
    let value = lit_int(-1, HirType::I32);
    let count = lit_int(4, HirType::I64);
    assert_eq!(
        decide_array_repeat(&value, &count, false),
        HirAllocStrategy::StackAlloca
    );
}

#[test]
fn non_replicable_small_zero_count_routes_libc_malloc_for_oversize() {
    // i32[N](0x12345678) → bytes differ, not replicable. Even though
    // total fits stack, codegen falls through to malloc + loop fill.
    let value = lit_int(0x12345678, HirType::I32);
    let count = lit_int(4, HirType::I64);
    assert_eq!(
        decide_array_repeat(&value, &count, false),
        HirAllocStrategy::LibcMalloc
    );
}

#[test]
fn zero_fill_above_stack_threshold_routes_libc_calloc() {
    // i32[20_000] zero-fill: 80_000 bytes > 32 KiB stack threshold,
    // well below huge-page threshold (2 MiB) → libc calloc.
    let value = lit_int(0, HirType::I32);
    let count = lit_int(20_000, HirType::I64);
    const _: () = assert!(20_000_u64 * 4 > STACK_ALLOC_BYTES_MAX);
    assert_eq!(
        decide_array_repeat(&value, &count, false),
        HirAllocStrategy::LibcCalloc
    );
}

#[test]
fn zero_fill_above_huge_threshold_routes_huge_calloc() {
    // f64[300_000] zero-fill: 2_400_000 bytes ≥ 2 MiB huge-page
    // threshold.
    let value = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::F64,
        HirExprKind::FloatLiteral(0.0),
    );
    let count = lit_int(300_000, HirType::I64);
    assert_eq!(
        decide_array_repeat(&value, &count, false),
        HirAllocStrategy::HugeCalloc
    );
}

#[test]
fn uninit_ok_skips_calloc_tier() {
    let value = lit_int(0, HirType::I32);
    let count = lit_int(20_000, HirType::I64);
    // Same payload as the calloc test but `uninit_ok = true` so
    // sema certified the zero-fill is wasted — drop to plain
    // malloc.
    assert_eq!(
        decide_array_repeat(&value, &count, true),
        HirAllocStrategy::LibcMalloc
    );
}

#[test]
fn dynamic_count_routes_libc_malloc() {
    let value = lit_int(0, HirType::I32);
    // Dynamic count: a Local read (non-literal) → no constant.
    let count = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I64,
        HirExprKind::Local(axle_hir::LocalId::new(0)),
    );
    assert_eq!(
        decide_array_repeat(&value, &count, false),
        HirAllocStrategy::LibcMalloc
    );
}

#[test]
fn bool_zero_fill_small_routes_stack_alloca() {
    // bool[16](false) → 16 bytes (Bool widens to i8) → stack alloca.
    let value = lit_bool(false);
    let count = lit_int(16, HirType::I64);
    assert_eq!(
        decide_array_repeat(&value, &count, false),
        HirAllocStrategy::StackAlloca
    );
}

#[test]
fn malloc_array_positive_literal_skips_runtime_check() {
    let m = HirMallocArray {
        elem: HirType::I32,
        count: Box::new(lit_int(16, HirType::I32)),
        strategy: HirAllocStrategy::default(),
        runtime_check: MallocRuntimeCheck::default(),
    };
    let (_, check) = decide_malloc_array(&m);
    assert_eq!(check, MallocRuntimeCheck::None);
}

#[test]
fn malloc_array_dynamic_count_keeps_runtime_check() {
    let m = HirMallocArray {
        elem: HirType::I32,
        count: Box::new(HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Local(axle_hir::LocalId::new(0)),
        )),
        strategy: HirAllocStrategy::default(),
        runtime_check: MallocRuntimeCheck::default(),
    };
    let (_, check) = decide_malloc_array(&m);
    assert_eq!(check, MallocRuntimeCheck::RequireNonZero);
}

#[test]
fn malloc_array_huge_total_routes_huge_alloc() {
    // i32[800_000] → 3_200_000 bytes ≥ 2 MiB.
    let m = HirMallocArray {
        elem: HirType::I32,
        count: Box::new(lit_int(800_000, HirType::I32)),
        strategy: HirAllocStrategy::default(),
        runtime_check: MallocRuntimeCheck::default(),
    };
    let (strat, _) = decide_malloc_array(&m);
    assert_eq!(strat, HirAllocStrategy::HugeAlloc);
}
