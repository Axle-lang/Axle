//! Aggregate-lowering IR-shape tests — tuple / array literal / array
//! repeat / scoped-path emission locked by inspecting the produced IR.
//! Kept out of `mod.rs` so the entry point stays wiring and re-exports.

use axle_common::DataInit;
use axle_diagnostics::Span;
use axle_hir_core::ids::{HirNodeId, ParamId};
use axle_hir_core::positions::{FieldIndex, VariantIndex};
use axle_hir_core::ty::{ArraySize, HirType};
use axle_hir_core::verdict::{
    ArrayCountCheck, ArrayCountProof, CountCeiling, FillElision, HirAllocStrategy,
};

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::{HirEnumVariant, HirFunction, HirParameter, HirProgram, HirTypeDef};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

use axle_codegen_llvm_kernel::ir::Context;

use crate::compile_hir_to_module;

/// `(10, 20, 30).1` lowers to an `extractvalue` of the loaded tuple struct at
/// index 1, with no GEP and no bounds branch. `compile_hir_to_module` emits
/// unoptimised IR, so the shape is what matters, not the folded constant.
#[test]
fn tuple_access_lowers_to_extractvalue() {
    let mk_int = |n: i128| {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(n),
        )
    };
    let tuple_ty = HirType::Tuple(vec![HirType::I32, HirType::I32, HirType::I32].into());
    let tuple = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        tuple_ty,
        HirExprKind::TupleInit(vec![mk_int(10), mk_int(20), mk_int(30)]),
    );
    let access = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::TupleAccess {
            base: Box::new(tuple),
            index: FieldIndex::new(1),
        },
    );
    let f = HirFunction {
        name: "pick".into(),
        return_type: HirType::I32,
        body: HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Return(Some(access)),
                Span::dummy(),
            )],
            Span::dummy(),
        ),
        span: Span::dummy(),
        ..Default::default()
    };
    let mut hir = HirProgram::new();
    hir.push_function(f);
    let ctx = Context::new();
    let module = compile_hir_to_module(&hir, &ctx, "t").unwrap();
    module.verify().unwrap();
    let ir = module.ir_text();
    assert!(
        ir.contains("extractvalue { i32, i32, i32 } %tuple.load, 1"),
        "tuple.1 must lower via `extractvalue … %tuple.load, 1` — IR was:\n{}",
        ir,
    );
    assert!(
        ir.contains("ret i32 %tuple.elem"),
        "the extracted element must be the returned value — IR was:\n{}",
        ir,
    );
}

/// `Color::Blue` on `enum Color { Red, Green, Blue }` must carry the
/// variant's sema-stamped discriminant (2), not `0`.
///
/// The function returns the **enum**, as sema builds it; returning `i32` is a
/// program sema cannot produce and would let a bare tag pass for an enum value.
#[test]
fn scoped_path_carries_the_stamped_discriminant() {
    let mut hir = HirProgram::new();
    let color_id = hir.add_type(HirTypeDef::Enum {
        name: "Color".into(),
        backing: HirType::I32,
        traits: Vec::new(),
        methods: Vec::new(),
        variants: vec![
            HirEnumVariant {
                name: "Red".into(),
                fields: vec![],
                discriminant: 0,
                span: Span::dummy(),
            },
            HirEnumVariant {
                name: "Green".into(),
                fields: vec![],
                discriminant: 1,
                span: Span::dummy(),
            },
            HirEnumVariant {
                name: "Blue".into(),
                fields: vec![],
                discriminant: 2,
                span: Span::dummy(),
            },
        ],
        span: Span::dummy(),
    });
    let ir = enum_return_ir(&mut hir, color_id, "pick", "Blue");
    assert!(
        ir.contains("ret %T.Color { i32 2 }"),
        "Color::Blue must return the enum carrying discriminant 2; IR was:\n{}",
        ir,
    );
}

/// Different variants carry different discriminants, so the lowering cannot
/// answer with a constant it did not read.
#[test]
fn scoped_path_variants_carry_distinct_discriminants() {
    let mut hir = HirProgram::new();
    let status_id = hir.add_type(HirTypeDef::Enum {
        name: "Status".into(),
        backing: HirType::I32,
        traits: Vec::new(),
        methods: Vec::new(),
        variants: vec![
            HirEnumVariant {
                name: "Ok".into(),
                fields: vec![],
                discriminant: 0,
                span: Span::dummy(),
            },
            HirEnumVariant {
                name: "Fail".into(),
                fields: vec![],
                discriminant: 1,
                span: Span::dummy(),
            },
        ],
        span: Span::dummy(),
    });
    enum_return_ir(&mut hir, status_id, "ok", "Ok");
    let ir = enum_return_ir(&mut hir, status_id, "fail", "Fail");
    assert!(
        ir.contains("ret %T.Status zeroinitializer"),
        "Ok carries discriminant 0, which prints as the zero aggregate\n{}",
        ir,
    );
    assert!(
        ir.contains("ret %T.Status { i32 1 }"),
        "Fail carries discriminant 1\n{}",
        ir,
    );
}

/// Compiles `fn <name>() : <enum> { return <enum>::<variant>; }` into `hir` and
/// returns the module's IR; both scoped-path tests pin the same construction.
fn enum_return_ir(
    hir: &mut HirProgram,
    enum_id: axle_hir_core::ids::TypeId,
    name: &str,
    variant: &str,
) -> String {
    let sp = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::User(enum_id),
        HirExprKind::ScopedPath {
            namespace: enum_id,
            name: variant.into(),
        },
    );
    hir.push_function(HirFunction {
        name: name.into(),
        return_type: HirType::User(enum_id),
        body: HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Return(Some(sp)), Span::dummy())],
            Span::dummy(),
        ),
        span: Span::dummy(),
        ..Default::default()
    });
    let ctx = Context::new();
    let module =
        compile_hir_to_module(hir, &ctx, "t").expect("a function returning an enum assembles");
    module
        .verify()
        .expect("the returned enum matches the return slot");
    module.ir_text()
}

/// Compiles `fn mk(): HeapOwned<T> { return T[count](value); }` and returns its
/// module IR. `fill_byte` stands in for the byte sema would stamp for `value`.
fn compile_repeat_ir(
    elem_ty: HirType,
    value: HirExprKind,
    count: i128,
    strategy: axle_hir_core::verdict::HirAllocStrategy,
    fill_byte: Option<u8>,
) -> String {
    let count_e = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::IntLiteral(count),
    );
    let value_e = HirExpr::new(HirNodeId::new(0), Span::dummy(), elem_ty.clone(), value);
    let repeat = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::HeapOwned(Box::new(elem_ty.clone())),
        HirExprKind::ArrayRepeat {
            value: Box::new(value_e),
            count: Box::new(count_e),
            fill_elision: FillElision::Written,
            strategy,
            fill_byte,
            headered: false,
            count_proof: Default::default(),
            data_init: Default::default(),
        },
    );
    let f = HirFunction {
        name: "mk".into(),
        return_type: HirType::HeapOwned(Box::new(elem_ty)),
        body: HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Return(Some(repeat)),
                Span::dummy(),
            )],
            Span::dummy(),
        ),
        span: Span::dummy(),
        ..Default::default()
    };
    let mut hir = HirProgram::new();
    hir.push_function(f);
    let ctx = Context::new();
    let module = compile_hir_to_module(&hir, &ctx, "t").unwrap();
    module.verify().unwrap();
    module.ir_text()
}

/// `T[count](false)` under `STACK_ALLOC_BYTES_MAX` lowers to an entry-block
/// `alloca [N x T]` plus one `@llvm.memset`, which lets `mem2reg` / `sroa`
/// promote individual slots.
#[test]
fn array_repeat_zero_init_small_uses_stack_alloca() {
    let ir = compile_repeat_ir(
        HirType::Bool,
        HirExprKind::BoolLiteral(false),
        500,
        HirAllocStrategy::StackAlloca,
        Some(0),
    );
    assert!(
        ir.contains("alloca [500 x i8]"),
        "small zero-fill must alloca [N x T] — IR was:\n{}",
        ir,
    );
    assert!(
        ir.contains("llvm.memset"),
        "small zero-fill stack path uses memset — IR was:\n{}",
        ir,
    );
    assert!(
        !ir.contains("@calloc") && !ir.contains("@malloc"),
        "small zero-fill must NOT call libc allocator — IR was:\n{}",
        ir,
    );
}

/// `T[count](false)` over `STACK_ALLOC_BYTES_MAX` falls through to
/// `calloc(count, sizeof(elem))`; `bool[40_000]` exceeds the stack budget.
#[test]
fn array_repeat_zero_init_large_uses_calloc() {
    let ir = compile_repeat_ir(
        HirType::Bool,
        HirExprKind::BoolLiteral(false),
        40_000,
        HirAllocStrategy::LibcZeroed,
        Some(0),
    );
    assert!(
        ir.contains("@calloc"),
        "large zero-fill must lower to calloc — IR was:\n{}",
        ir,
    );
    assert!(
        !ir.contains("llvm.memset"),
        "calloc path must skip the explicit memset — IR was:\n{}",
        ir,
    );
    assert!(
        !ir.contains("arr.fill.body"),
        "calloc path must skip the open-coded fill loop — IR was:\n{}",
        ir,
    );
}

/// [`compile_repeat_ir`] with `fill_elision` threaded, for the heap paths whose fill
/// is skipped.
fn compile_repeat_ir_uninit(
    elem_ty: HirType,
    value: HirExprKind,
    count: i128,
    strategy: axle_hir_core::verdict::HirAllocStrategy,
    fill_elision: FillElision,
) -> String {
    let count_e = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::IntLiteral(count),
    );
    // `fill_elision` skips the fill entirely, so its byte is irrelevant.
    let fill_byte = None;
    let value_e = HirExpr::new(HirNodeId::new(0), Span::dummy(), elem_ty.clone(), value);
    let repeat = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::HeapOwned(Box::new(elem_ty.clone())),
        HirExprKind::ArrayRepeat {
            value: Box::new(value_e),
            count: Box::new(count_e),
            fill_elision,
            strategy,
            fill_byte,
            headered: false,
            count_proof: Default::default(),
            data_init: Default::default(),
        },
    );
    let f = HirFunction {
        name: "mk".into(),
        return_type: HirType::HeapOwned(Box::new(elem_ty)),
        body: HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Return(Some(repeat)),
                Span::dummy(),
            )],
            Span::dummy(),
        ),
        span: Span::dummy(),
        ..Default::default()
    };
    let mut hir = HirProgram::new();
    hir.push_function(f);
    let ctx = Context::new();
    let module = compile_hir_to_module(&hir, &ctx, "t").unwrap();
    module.verify().unwrap();
    module.ir_text()
}

/// A stamped `HugeZeroed` calls `__axle_runtime_huge_calloc`, never libc
/// `calloc`: allocating with libc while the scope-exit free munmaps would pair
/// mismatched deallocators and corrupt the heap.
#[test]
fn test_array_repeat_huge_calloc_uses_huge_allocator() {
    let ir = compile_repeat_ir(
        HirType::I32,
        HirExprKind::IntLiteral(0),
        1_000_000,
        HirAllocStrategy::HugeZeroed,
        Some(0),
    );
    assert!(
        ir.contains("@__axle_runtime_huge_calloc"),
        "HugeZeroed must lower to __axle_runtime_huge_calloc — IR was:\n{}",
        ir,
    );
    assert!(
        !ir.contains("@calloc("),
        "HugeZeroed must NOT call libc calloc — IR was:\n{}",
        ir,
    );
}

/// A stamped `HugeUnzeroed` with a non-zero fill calls
/// `__axle_runtime_huge_alloc`, never libc `malloc`, for the same pairing reason.
#[test]
fn test_array_repeat_huge_alloc_uses_huge_allocator() {
    let ir = compile_repeat_ir(
        HirType::I32,
        // 0x01020304 is not byte-replicable → malloc + fill path.
        HirExprKind::IntLiteral(0x0102_0304),
        1_000_000,
        HirAllocStrategy::HugeUnzeroed,
        None,
    );
    assert!(
        ir.contains("@__axle_runtime_huge_alloc"),
        "HugeUnzeroed must lower to __axle_runtime_huge_alloc — IR was:\n{}",
        ir,
    );
    assert!(
        !ir.contains("@malloc("),
        "HugeUnzeroed must NOT call libc malloc — IR was:\n{}",
        ir,
    );
}

/// A stamped `LibcUnzeroed` with a non-byte-replicable fill above the
/// stack threshold must allocate via libc `malloc` and fill through
/// the open-coded `arr.fill.body` loop (memset cannot replicate a
/// multi-byte pattern).
#[test]
fn test_array_repeat_malloc_nonreplicable_uses_fill_loop() {
    let ir = compile_repeat_ir(
        HirType::I32,
        HirExprKind::IntLiteral(0x0102_0304),
        40_000,
        HirAllocStrategy::LibcUnzeroed,
        None,
    );
    assert!(
        ir.contains("@malloc("),
        "LibcUnzeroed must call libc malloc — IR was:\n{}",
        ir,
    );
    assert!(
        ir.contains("arr.fill.body"),
        "a non-byte-replicable fill must use the open-coded loop — IR was:\n{}",
        ir,
    );
    assert!(
        !ir.contains("@__axle_runtime_huge_alloc"),
        "LibcUnzeroed must NOT call the huge allocator — IR was:\n{}",
        ir,
    );
}

/// `fill_elision` on a stamped `HugeUnzeroed` routes to the huge allocator (the
/// tier comes from the strategy, not the fill) and emits no fill at all.
#[test]
fn test_array_repeat_uninit_huge_skips_fill() {
    let ir = compile_repeat_ir_uninit(
        HirType::I32,
        HirExprKind::IntLiteral(0),
        1_000_000,
        HirAllocStrategy::HugeUnzeroed,
        FillElision::Elided,
    );
    assert!(
        ir.contains("@__axle_runtime_huge_alloc"),
        "uninit HugeUnzeroed must lower to __axle_runtime_huge_alloc — IR was:\n{}",
        ir,
    );
    assert!(
        !ir.contains("arr.fill.body") && !ir.contains("llvm.memset"),
        "an elided fill must skip every fill — IR was:\n{}",
        ir,
    );
}

/// Error case: `array_repeat` with a strategy it never receives (`ArenaBump`)
/// surfaces an internal error instead of emitting the wrong tier.
#[test]
fn test_array_repeat_arena_strategy_is_internal_error() {
    let count_e = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::IntLiteral(8),
    );
    let value_e = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::IntLiteral(0),
    );
    let repeat = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::HeapOwned(Box::new(HirType::I32)),
        HirExprKind::ArrayRepeat {
            value: Box::new(value_e),
            count: Box::new(count_e),
            fill_elision: FillElision::Written,
            strategy: HirAllocStrategy::ArenaBump,
            // Rejected on the strategy before any fill is emitted.
            fill_byte: None,
            headered: false,
            count_proof: Default::default(),
            data_init: Default::default(),
        },
    );
    let f = HirFunction {
        name: "mk".into(),
        return_type: HirType::HeapOwned(Box::new(HirType::I32)),
        body: HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Return(Some(repeat)),
                Span::dummy(),
            )],
            Span::dummy(),
        ),
        span: Span::dummy(),
        ..Default::default()
    };
    let mut hir = HirProgram::new();
    hir.push_function(f);
    let ctx = Context::new();
    assert!(
        compile_hir_to_module(&hir, &ctx, "t").is_err(),
        "an ArenaBump strategy on ArrayRepeat must be rejected as an internal error",
    );
}

fn mk_int(n: i128) -> HirExpr {
    HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::IntLiteral(n),
    )
}

/// Compile `fn f() : <ret> { return <body>; }` and return the IR.
fn compile_return_ir(ret_ty: HirType, body: HirExpr) -> String {
    let f = HirFunction {
        name: "f".into(),
        return_type: ret_ty,
        body: HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Return(Some(body)), Span::dummy())],
            Span::dummy(),
        ),
        span: Span::dummy(),
        ..Default::default()
    };
    let mut hir = HirProgram::new();
    hir.push_function(f);
    let ctx = Context::new();
    let module = compile_hir_to_module(&hir, &ctx, "t").unwrap();
    module.verify().unwrap();
    module.ir_text()
}

/// `[a, b, c]` of constant `i32`s **is** an LLVM constant array: no alloca,
/// per-slot store or load-back.
#[test]
fn test_array_init_all_constant_folds_to_one_constant_array() {
    use axle_hir_core::ty::ArraySize;
    let arr_ty = HirType::Array {
        elem: Box::new(HirType::I32),
        size: ArraySize::Static(3),
    };
    let arr = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        arr_ty.clone(),
        HirExprKind::ArrayInit(vec![mk_int(10), mk_int(20), mk_int(30)]),
    );
    let ir = compile_return_ir(arr_ty, arr);
    assert!(
        ir.contains("[i32 10, i32 20, i32 30]"),
        "a constant literal must lower to one constant array — IR was:\n{}",
        ir,
    );
    assert!(
        !ir.contains("alloca [3 x i32]"),
        "a constant literal needs no construction buffer — IR was:\n{}",
        ir,
    );
    assert!(
        !ir.contains("store i32 10"),
        "a constant literal emits no per-slot store — IR was:\n{}",
        ir,
    );
}

/// The other half: one non-constant element sends the literal back to the alloca
/// + slot-by-slot store + load-back shape; the fold is never a correctness gate.
#[test]
fn test_array_init_with_a_runtime_element_stores_each_slot() {
    let arr_ty = HirType::Array {
        elem: Box::new(HirType::I32),
        size: ArraySize::Static(3),
    };
    use axle_hir_core::ids::ParamId;

    // A parameter read is the one leaf no constant folding can reach.
    // (An `ArithBinary` of two literals would not do: LLVM folds
    // `add i32 10, 20` at construction and the array stays constant.)
    use axle_hir::program::HirParameter;
    let runtime = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::Param(ParamId::new(0)),
    );
    let arr = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        arr_ty.clone(),
        HirExprKind::ArrayInit(vec![mk_int(10), runtime, mk_int(30)]),
    );
    let f = HirFunction {
        name: "f".into(),
        params: vec![HirParameter {
            id: ParamId::new(0),
            name: "p".into(),
            ty: HirType::I32,
            ..Default::default()
        }],
        return_type: arr_ty,
        body: HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Return(Some(arr)), Span::dummy())],
            Span::dummy(),
        ),
        span: Span::dummy(),
        ..Default::default()
    };
    let mut hir = HirProgram::new();
    hir.push_function(f);
    let ctx = Context::new();
    let module = compile_hir_to_module(&hir, &ctx, "t").unwrap();
    module.verify().unwrap();
    let ir = module.ir_text();
    assert!(
        ir.contains("alloca [3 x i32]"),
        "a literal with a runtime element must alloca [N x T] — IR was:\n{}",
        ir,
    );
    assert!(
        ir.contains("store i32 10") && ir.contains("store i32 30"),
        "each element must be stored into its slot — IR was:\n{}",
        ir,
    );
}

/// `[true, false]` widens each `Bool` to its `i8` storage shape **before** the
/// constant fold sees it, so the array is `[2 x i8]`, never `[2 x i1]`; folding
/// to a constant does not excuse the mismatch `widen_to_storage` prevents.
#[test]
fn test_array_init_bool_widens_to_i8_storage() {
    let arr_ty = HirType::Array {
        elem: Box::new(HirType::Bool),
        size: ArraySize::Static(2),
    };
    let mk_bool = |b: bool| {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Bool,
            HirExprKind::BoolLiteral(b),
        )
    };
    let arr = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        arr_ty.clone(),
        HirExprKind::ArrayInit(vec![mk_bool(true), mk_bool(false)]),
    );
    let ir = compile_return_ir(arr_ty, arr);
    assert!(
        ir.contains("[2 x i8]"),
        "a bool array must use i8 storage slots — IR was:\n{}",
        ir,
    );
    assert!(
        !ir.contains("[2 x i1]") && !ir.contains("i1 true"),
        "bool elements must widen to i8 before the fold — IR was:\n{}",
        ir,
    );
}

/// `(1, 2, 3)` allocas the tuple struct, stores each field through a struct GEP
/// and loads it back. Unlike arrays, tuples keep `i1` for `Bool`.
#[test]
fn test_tuple_init_allocas_and_stores_fields() {
    let tuple_ty = HirType::Tuple(vec![HirType::I32, HirType::I32, HirType::I32].into());
    let tuple = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        tuple_ty.clone(),
        HirExprKind::TupleInit(vec![mk_int(1), mk_int(2), mk_int(3)]),
    );
    let ir = compile_return_ir(tuple_ty, tuple);
    assert!(
        ir.contains("alloca { i32, i32, i32 }"),
        "tuple init must alloca the tuple struct — IR was:\n{}",
        ir,
    );
    assert!(
        ir.contains("store i32 1") && ir.contains("store i32 3"),
        "each tuple field must be stored — IR was:\n{}",
        ir,
    );
}

/// `fn mk(n : i32) : owned<i32> { return i32[n](0x01020304); }`: a **dynamic**
/// count with a non-byte-replicable fill on `LibcUnzeroed`. Stack and calloc both
/// need a constant count, so this reaches `new_array_buffer`'s dynamic path,
/// where the checked-overflow byte size makes a huge `n` trap instead of wrapping
/// into an undersized allocation the fill loop writes past.
#[test]
fn test_array_repeat_dynamic_count_uses_checked_size_and_fill_loop() {
    let count_e = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::Param(ParamId::new(0)),
    );
    let value_e = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        // Not byte-replicable → open-coded fill loop, matching a runtime
        // `n` (a const-fold of the count is unavailable either way).
        HirExprKind::IntLiteral(0x0102_0304),
    );
    let repeat = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::HeapOwned(Box::new(HirType::I32)),
        HirExprKind::ArrayRepeat {
            value: Box::new(value_e),
            count: Box::new(count_e),
            fill_elision: FillElision::Written,
            strategy: HirAllocStrategy::LibcUnzeroed,
            fill_byte: None,
            headered: false,
            count_proof: Default::default(),
            data_init: Default::default(),
        },
    );
    let f = HirFunction {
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
                HirStmtKind::Return(Some(repeat)),
                Span::dummy(),
            )],
            Span::dummy(),
        ),
        span: Span::dummy(),
        ..Default::default()
    };
    let mut hir = HirProgram::new();
    hir.push_function(f);
    let ctx = Context::new();
    let module = compile_hir_to_module(&hir, &ctx, "t").unwrap();
    module.verify().unwrap();
    let ir = module.ir_text();
    assert!(
        ir.contains("llvm.umul.with.overflow.i64"),
        "a dynamic-count array_repeat must size the buffer with the checked-multiply intrinsic — IR was:\n{}",
        ir,
    );
    assert!(
        ir.contains("@malloc("),
        "the dynamic-count path must still route through libc malloc — IR was:\n{}",
        ir,
    );
    assert!(
        ir.contains("arr.fill.body"),
        "a non-byte-replicable fill must use the open-coded loop — IR was:\n{}",
        ir,
    );
}

/// A constant zero-fill of exactly `MEMCPY_INLINE_MAX_BYTES` on the **heap**
/// fill path (`emit_memset_fill`; the stack path always emits a plain `memset`)
/// lowers through `@llvm.memset.inline`, never a libc call. The threshold is
/// inclusive: `total <= MEMCPY_INLINE_MAX_BYTES`.
#[test]
fn test_array_repeat_memset_fill_at_threshold_uses_inline_memset() {
    let ir = compile_repeat_ir(
        HirType::Bool,
        HirExprKind::BoolLiteral(false),
        64,
        HirAllocStrategy::LibcUnzeroed,
        Some(0),
    );
    assert!(
        ir.contains("llvm.memset.inline"),
        "a 64-byte constant zero-fill must use the inline memset intrinsic — IR was:\n{}",
        ir,
    );
}

/// `(10, 20, 30).2` reads the last element: the `extractvalue` index comes from the
/// access, so a read cannot fall back to the first slot.
#[test]
fn test_tuple_access_last_element_extracts_index_two() {
    let tuple_ty = HirType::Tuple(vec![HirType::I32, HirType::I32, HirType::I32].into());
    let tuple = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        tuple_ty,
        HirExprKind::TupleInit(vec![mk_int(10), mk_int(20), mk_int(30)]),
    );
    let access = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::TupleAccess {
            base: Box::new(tuple),
            index: FieldIndex::new(2),
        },
    );
    let ir = compile_return_ir(HirType::I32, access);
    assert!(
        ir.contains("extractvalue { i32, i32, i32 } %tuple.load, 2"),
        "tuple.2 must extract struct index 2 — IR was:\n{ir}",
    );
}

/// `(1, 2, 3)` stores its last element through the struct GEP at index 2, so the
/// value and the field it lands in agree.
#[test]
fn test_tuple_init_last_element_is_stored_through_gep_index_two() {
    let tuple_ty = HirType::Tuple(vec![HirType::I32, HirType::I32, HirType::I32].into());
    let tuple = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        tuple_ty.clone(),
        HirExprKind::TupleInit(vec![mk_int(1), mk_int(2), mk_int(3)]),
    );
    let ir = compile_return_ir(tuple_ty, tuple);
    assert!(
        ir.contains("i32 0, i32 2"),
        "the third tuple field must be addressed at struct index 2 — IR was:\n{ir}",
    );
    assert!(
        ir.contains("store i32 3,"),
        "the third element's value must be stored — IR was:\n{ir}",
    );
}

/// `[7]` of one constant folds to a constant array, like a longer literal: a
/// single-element literal is no exception to the fold.
#[test]
fn test_array_init_single_constant_element_folds_to_constant_array() {
    let arr_ty = HirType::Array {
        elem: Box::new(HirType::I32),
        size: ArraySize::Static(1),
    };
    let arr = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        arr_ty.clone(),
        HirExprKind::ArrayInit(vec![mk_int(5)]),
    );
    let ir = compile_return_ir(arr_ty, arr);
    assert!(
        ir.contains("[i32 5]"),
        "a one-element constant literal must lower to a constant array — IR was:\n{ir}",
    );
    assert!(
        !ir.contains("alloca [1 x i32]"),
        "a one-element constant literal needs no construction buffer — IR was:\n{ir}",
    );
}

/// `tuple (true)` keeps the `i1` the tuple type maps `Bool` to, where an array's
/// elements are byte-wide `i8` slots.
#[test]
fn test_tuple_init_bool_element_keeps_i1_storage() {
    let tuple_ty = HirType::Tuple(vec![HirType::Bool].into());
    let flag = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::Bool,
        HirExprKind::BoolLiteral(true),
    );
    let tuple = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        tuple_ty.clone(),
        HirExprKind::TupleInit(vec![flag]),
    );
    let ir = compile_return_ir(tuple_ty, tuple);
    assert!(
        ir.contains("alloca { i1 }"),
        "a tuple with a Bool element must alloca the i1 struct — IR was:\n{ir}",
    );
    assert!(
        !ir.contains("{ i8 }"),
        "a tuple must not widen Bool to i8 storage — IR was:\n{ir}",
    );
}

/// `fill_byte` replicable across the element (`0x01` in every byte of an `i32`) on a
/// heap buffer above the stack budget is a `memset`, not the open-coded fill loop.
#[test]
fn test_array_repeat_replicable_fill_byte_uses_memset_not_fill_loop() {
    let ir = compile_repeat_ir(
        HirType::I32,
        HirExprKind::IntLiteral(0x0101_0101),
        40_000,
        HirAllocStrategy::LibcUnzeroed,
        Some(1),
    );
    assert!(
        ir.contains("llvm.memset"),
        "a stamped replicable fill must lower to a memset — IR was:\n{ir}",
    );
    assert!(
        !ir.contains("arr.fill.body"),
        "a stamped replicable fill must not open-code the fill loop — IR was:\n{ir}",
    );
}

/// `fill_elision` on a `LibcUnzeroed` buffer skips the fill as it does on the huge tier:
/// the allocation is returned as is, with neither a fill loop nor a memset.
#[test]
fn test_array_repeat_uninit_malloc_skips_the_fill_loop() {
    let ir = compile_repeat_ir_uninit(
        HirType::I32,
        HirExprKind::IntLiteral(0x0102_0304),
        40_000,
        HirAllocStrategy::LibcUnzeroed,
        FillElision::Elided,
    );
    assert!(
        ir.contains("@malloc("),
        "uninit LibcUnzeroed must still call libc malloc — IR was:\n{ir}",
    );
    assert!(
        !ir.contains("arr.fill.body") && !ir.contains("llvm.memset"),
        "an elided fill must skip every fill on the malloc tier — IR was:\n{ir}",
    );
}

/// `E::Target(fields…)` for `enum E { Empty, Target(fields) }`, where `Target`
/// carries the discriminant 99 (not its index 1), returned from `fn mk() : E`.
fn enum_target_ctor_ir(fields: Vec<HirType>, payload: Vec<HirExpr>) -> String {
    let mut hir = HirProgram::new();
    let enum_id = hir.add_type(HirTypeDef::Enum {
        name: "E".into(),
        backing: HirType::I32,
        traits: Vec::new(),
        methods: Vec::new(),
        variants: vec![
            HirEnumVariant {
                name: "Empty".into(),
                fields: vec![],
                discriminant: 0,
                span: Span::dummy(),
            },
            HirEnumVariant {
                name: "Target".into(),
                fields,
                discriminant: 99,
                span: Span::dummy(),
            },
        ],
        span: Span::dummy(),
    });
    let ctor = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::User(enum_id),
        HirExprKind::EnumCtor {
            enum_ty: enum_id,
            variant_index: VariantIndex::new(1),
            discriminant: 99,
            payload,
        },
    );
    hir.push_function(HirFunction {
        name: "mk".into(),
        return_type: HirType::User(enum_id),
        body: HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Return(Some(ctor)), Span::dummy())],
            Span::dummy(),
        ),
        span: Span::dummy(),
        ..Default::default()
    });
    let ctx = Context::new();
    let module = compile_hir_to_module(&hir, &ctx, "t").expect("an enum constructor must assemble");
    module
        .verify()
        .expect("the constructed enum must match the return slot");
    module.ir_text()
}

/// The tag word takes the stamped discriminant, not the variant's index: the index
/// selects the payload layout, and the two numbers are different here.
#[test]
fn test_enum_ctor_writes_discriminant_into_tag_not_index() {
    let ir = enum_target_ctor_ir(vec![HirType::I32], vec![mk_int(42)]);
    assert!(
        ir.contains("store i32 99,"),
        "the tag must carry the discriminant 99 — IR was:\n{ir}",
    );
    assert!(
        ir.contains("store i32 42,"),
        "the payload must be stored into its field — IR was:\n{ir}",
    );
}

/// The second payload field of `Target(7, 9)` is addressed at struct index 1 of the
/// variant's payload layout; the first field at index 0 would otherwise overlay it.
#[test]
fn test_enum_ctor_payload_fields_address_their_own_index() {
    let wide = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I64,
        HirExprKind::IntLiteral(9),
    );
    let ir = enum_target_ctor_ir(vec![HirType::I32, HirType::I64], vec![mk_int(7), wide]);
    assert!(
        ir.lines()
            .any(|l| l.contains("enum.field.ptr") && l.contains("i32 0, i32 1")),
        "the second payload field must be addressed at index 1 — IR was:\n{ir}",
    );
    assert!(
        ir.contains("store i64 9,"),
        "the second payload value must be stored — IR was:\n{ir}",
    );
}

/// A constructor with an empty payload writes only the tag: no payload storage is
/// addressed, so no part of the union is written beyond the zeroing.
#[test]
fn test_enum_ctor_empty_payload_addresses_no_payload_storage() {
    let ir = enum_target_ctor_ir(vec![HirType::I32], vec![]);
    assert!(
        !ir.contains(crate::labels::LL_ENUM_PAYLOAD_GEP),
        "an empty payload must not address the payload union — IR was:\n{ir}",
    );
    assert!(
        !ir.contains(crate::labels::LL_ENUM_FIELD_GEP),
        "an empty payload must not address any payload field — IR was:\n{ir}",
    );
}

/// A constant zero-fill **above** `MEMCPY_INLINE_MAX_BYTES` on the same path
/// keeps the regular `@llvm.memset.p0.i64`, since inlining it would bloat the
/// function with individual stores.
#[test]
fn test_array_repeat_memset_fill_above_threshold_uses_regular_memset_not_inline() {
    let ir = compile_repeat_ir(
        HirType::Bool,
        HirExprKind::BoolLiteral(false),
        20_000,
        HirAllocStrategy::LibcUnzeroed,
        Some(0),
    );
    assert!(
        !ir.contains("llvm.memset.inline"),
        "a 20000-byte constant zero-fill must NOT use the inline memset intrinsic — IR was:\n{}",
        ir,
    );
    assert!(
        ir.contains("llvm.memset.p0.i64") || ir.contains("llvm.memset.p0i8.i64"),
        "a 20000-byte constant zero-fill must use the regular (non-inline) memset intrinsic — IR was:\n{}",
        ir,
    );
}

/// `fn mk(n : i32) : own<i32> { return i32[n](0); }` headered, so the buffer goes
/// through the shared `new T[n]` path with the proof sema stamped on the node.
fn compile_headered_repeat_ir(count_proof: ArrayCountProof) -> String {
    compile_headered_fill_ir(count_proof, 0, DataInit::Zeroed)
}

/// [`compile_headered_repeat_ir`] with the fill the node writes and the
/// `data_init` sema stamped beside it; the fill is one byte, which sema stamps
/// as the replicated fill byte.
fn compile_headered_fill_ir(count_proof: ArrayCountProof, fill: u8, data_init: DataInit) -> String {
    let fill_byte = Some(fill);
    let count_e = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::Param(ParamId::new(0)),
    );
    let value_e = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::IntLiteral(i128::from(fill)),
    );
    let repeat = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::HeapOwned(Box::new(HirType::I32)),
        HirExprKind::ArrayRepeat {
            value: Box::new(value_e),
            count: Box::new(count_e),
            fill_elision: FillElision::Written,
            strategy: HirAllocStrategy::LibcUnzeroed,
            fill_byte,
            headered: true,
            count_proof: Box::new(count_proof),
            data_init,
        },
    );
    let f = HirFunction {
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
                HirStmtKind::Return(Some(repeat)),
                Span::dummy(),
            )],
            Span::dummy(),
        ),
        span: Span::dummy(),
        ..Default::default()
    };
    let mut hir = HirProgram::new();
    hir.push_function(f);
    let ctx = Context::new();
    let module = compile_hir_to_module(&hir, &ctx, "t").unwrap();
    module.verify().unwrap();
    module.ir_text()
}

/// The `data_init` stamped beside a headered fill is what the allocation obeys:
/// a zero fill is the allocator's own zeroing, a non-zero fill is written over an
/// unzeroed block. Codegen combines no second stamp to choose.
#[test]
fn test_headered_array_repeat_zeroes_the_block_only_when_sema_stamped_it_zeroed() {
    let zeroed = compile_headered_fill_ir(ArrayCountProof::default(), 0, DataInit::Zeroed);
    let unzeroed = compile_headered_fill_ir(ArrayCountProof::default(), 7, DataInit::Unzeroed);
    const CLEARS_THE_BLOCK: &str = "i8 0, i64 %arr.size.add.val";
    assert!(
        zeroed.contains(CLEARS_THE_BLOCK),
        "a block stamped zeroed is cleared by the allocation — IR:\n{zeroed}",
    );
    assert!(
        !unzeroed.contains(CLEARS_THE_BLOCK),
        "an unzeroed block is not cleared first — IR:\n{unzeroed}",
    );
    assert!(
        unzeroed.contains("i8 7"),
        "the non-zero fill still writes every slot — IR:\n{unzeroed}",
    );
    // The stamp decides, not the fill byte: a zeroed stamp over a non-zero fill
    // clears the block (the conservative answer an unstamped node gets) and
    // still writes the fill after it.
    let stamped_over_fill =
        compile_headered_fill_ir(ArrayCountProof::default(), 7, DataInit::Zeroed);
    assert!(
        stamped_over_fill.contains(CLEARS_THE_BLOCK) && stamped_over_fill.contains("i8 7"),
        "the stamp, not the fill byte, decides the clearing — IR:\n{stamped_over_fill}",
    );
}

/// A headered `T[n](v)` whose count nothing proved keeps both guards: the sign
/// test and the checked size product. Codegen takes neither decision itself.
#[test]
fn test_headered_array_repeat_without_a_proof_keeps_both_count_guards() {
    let ir = compile_headered_repeat_ir(ArrayCountProof::default());
    assert!(
        ir.contains(crate::labels::LL_ARR_SIZE_CMP),
        "an unproven count must be sign-checked — IR was:\n{ir}",
    );
    assert!(
        ir.contains(crate::labels::LL_UMUL_OVF_I64),
        "an unproven count must keep the checked product — IR was:\n{ir}",
    );
}

/// The proof on the node is what discharges the guards, so the same count with
/// a stamped proof carries neither.
#[test]
fn test_headered_array_repeat_with_a_stamped_proof_drops_both_count_guards() {
    const SMALL_CEILING: u64 = 1000;
    let ir = compile_headered_repeat_ir(ArrayCountProof {
        check: ArrayCountCheck::None,
        ceiling: CountCeiling::AtMost(SMALL_CEILING),
    });
    assert!(
        !ir.contains(crate::labels::LL_ARR_SIZE_CMP),
        "a proven non-negative count must not be sign-checked — IR was:\n{ir}",
    );
    assert!(
        !ir.contains(crate::labels::LL_UMUL_OVF_I64),
        "a bounded count needs no checked product — IR was:\n{ir}",
    );
}
