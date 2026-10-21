//! Integration tests for `mem/`: field reads/writes, index
//! reads/writes, struct init, malloc-array. Each test compiles a
//! tiny `HirProgram` with `compile_hir_to_module` and inspects
//! the produced LLVM IR.

use axle_common::abi::symbol;
use axle_common::{Mutability, OwnershipKind};
use axle_diagnostics::Span;
use axle_hir::{
    AccessBytes, ArithOp, ArrayElementCleanup, ArraySize, BoundsCheckPolicy, HirAllocStrategy,
    HirBlock, HirExpr, HirExprKind, HirField, HirFieldInit, HirFunction, HirIndexExpr,
    HirLenSource, HirNodeId, HirParameter, HirProgram, HirStmt, HirStmtKind, HirType, HirTypeDef,
    IndexSignedness, LoadAbiAttrs, MallocRuntimeCheck, ParamAbiAttrs, ParamId, ScalarSignedness,
    SlotClass, Visibility,
};

use axle_codegen_kernel::ir::Context;

use crate::hir_codegen::compile_hir_to_module;

fn int(v: i128) -> HirExpr {
    HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::IntLiteral(v),
    )
}

#[test]
fn struct_init_and_field_access_compile() {
    // Point { x: i32, y: i32 }; fn f() : i32 {
    //   return StructInit(Point { x:1, y:2 }).x;
    // }
    let mut hir = HirProgram::new();
    let point_id = hir.add_type(HirTypeDef::Struct {
        name: "Point".into(),
        fields: vec![
            HirField {
                name: "x".into(),
                ty: HirType::I32,
                span: Span::dummy(),
                visibility: Visibility::Public,
            },
            HirField {
                name: "y".into(),
                ty: HirType::I32,
                span: Span::dummy(),
                visibility: Visibility::Public,
            },
        ],
        implements: vec![],
        methods: vec![],
        span: Span::dummy(),
        type_params: Vec::new(),
        type_args: Vec::new(),
        template_id: None,
    });
    let init = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::User(point_id),
        HirExprKind::StructInit(axle_hir::HirStructInit {
            ty: point_id,
            fields: vec![
                HirFieldInit {
                    index: 0,
                    value: int(1),
                    span: Span::dummy(),
                },
                HirFieldInit {
                    index: 1,
                    value: int(2),
                    span: Span::dummy(),
                },
            ],
            name_span: Span::dummy(),
        }),
    );
    let field_x = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::Field(axle_hir::HirFieldExpr {
            receiver: Box::new(init),
            index: 0,
            origin: point_id,
            load_attrs: Default::default(),
            bytes: AccessBytes::default(),
        }),
    );
    let f = HirFunction {
        name: "f".into(),
        return_type: HirType::I32,
        body: HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Return(Some(field_x)),
                Span::dummy(),
            )],
            Span::dummy(),
        ),
        span: Span::dummy(),
        ..Default::default()
    };
    hir.push_function(f);
    let ctx = Context::new();
    compile_hir_to_module(&hir, &ctx, "t")
        .unwrap()
        .verify()
        .unwrap();
}

/// `new ClassWithCtor()` must invoke `ClassWithCtor::__ctor(ptr)`
/// after zero-init. Builds a tiny class with a constructor body,
/// calls `new Box(7)` from a function, and asserts the emitted
/// IR contains a call to `Box::__ctor`.
#[test]
fn heap_alloc_invokes_registered_constructor() {
    use axle_hir::{naming, HirParameter};

    let mut hir = HirProgram::new();

    // Type def — `class Box { pub(file) value : i32 }`.
    let box_id = hir.add_type(HirTypeDef::Class {
        name: "Box".into(),
        base: None,
        traits: vec![],
        fields: vec![HirField {
            name: "value".into(),
            ty: HirType::I32,
            span: Span::dummy(),
            visibility: Visibility::Public,
        }],
        methods: vec![],
        type_params: vec![],
        type_args: vec![],
        template_id: None,
        span: Span::dummy(),
        facts: Default::default(),
    });

    // Ctor `Box::__ctor(self : ptr<Box>, v : i32) { }`.
    let ctor = HirFunction {
        name: "Box::__ctor".into(),
        params: vec![
            HirParameter {
                id: ParamId::new(0),
                name: naming::SELF_PARAM_NAME.into(),
                ty: HirType::HeapOwned(Box::new(HirType::User(box_id))),
                ownership: OwnershipKind::Borrowed,
                span: Span::dummy(),
                slot_class: SlotClass::default(),
                abi_attrs: ParamAbiAttrs::default(),
                container_move: Default::default(),
                rc_convention: Default::default(),
                nullability: Default::default(),
            },
            HirParameter {
                id: ParamId::new(1),
                name: "v".into(),
                ty: HirType::I32,
                ownership: OwnershipKind::Borrowed,
                span: Span::dummy(),
                slot_class: SlotClass::default(),
                abi_attrs: ParamAbiAttrs::default(),
                container_move: Default::default(),
                rc_convention: Default::default(),
                nullability: Default::default(),
            },
        ],
        return_type: HirType::Unit,
        body: HirBlock::new(vec![], Span::dummy()),
        span: Span::dummy(),
        ..Default::default()
    };
    hir.push_function(ctor);

    // Caller `fn make() { new Box(7); }`.
    let alloc = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::HeapOwned(Box::new(HirType::User(box_id))),
        HirExprKind::HeapAlloc(axle_hir::HirAllocation {
            ctor: Default::default(),
            ctor_fid: None,
            ty: box_id,
            args: vec![int(7)],
            strategy: HirAllocStrategy::default(),
            unwind: Default::default(),
            escape: Default::default(),
        }),
    );
    let make = HirFunction {
        name: "make".into(),
        return_type: HirType::Unit,
        body: HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(alloc), Span::dummy())],
            Span::dummy(),
        ),
        span: Span::dummy(),
        ..Default::default()
    };
    hir.push_function(make);

    let ctx = Context::new();
    let module = compile_hir_to_module(&hir, &ctx, "t").unwrap();
    module.verify().unwrap();
    let ir = module.ir_text();
    assert!(
        ir.contains("call") && ir.contains("Box::__ctor"),
        "heap_alloc must emit a call to Box::__ctor — IR was:\n{}",
        ir,
    );
}

/// Regression: `malloc<T>(count)` must lower to `@malloc`, not
/// `alloca` — a stack alloca returned across function boundaries
/// would be a use-after-free.
#[test]
fn malloc_array_lowers_to_heap_not_stack() {
    let malloc_arr = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::HeapOwned(Box::new(HirType::I32)),
        HirExprKind::MallocArray(axle_hir::HirMallocArray {
            elem: HirType::I32,
            count: Box::new(int(16)),
            strategy: HirAllocStrategy::LibcMalloc,
            // Literal-positive count: sema's alloc_routing would
            // stamp `None`; the test bypasses the analysis pass so
            // we mirror the decision here.
            runtime_check: MallocRuntimeCheck::None,
            zero_data: false,
            supersedes: None,
            confinement: Default::default(),
        }),
    );
    let f = HirFunction {
        name: "mk".into(),
        return_type: HirType::HeapOwned(Box::new(HirType::I32)),
        body: HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Return(Some(malloc_arr)),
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
        ir.contains("@malloc"),
        "malloc<T>(count) must call @malloc — IR was:\n{}",
        ir,
    );
    assert!(
        // The *instruction*, not the substring: a panic message baked into the
        // module ("array allocation: out of memory") carries "alloca" inside
        // "allocation", and a bare `contains` reads that as a stack
        // allocation. ` = alloca ` is what an alloca actually looks like.
        !ir.lines().any(|l| l.contains(" = alloca ")),
        "malloc<T>(count) must not stack-alloca — IR was:\n{}",
        ir,
    );
}

/// A fixture program whose one function binds `malloc<i32>(16)` stamped `strategy`
/// to a local it never returns.
fn frame_buffer_program(strategy: HirAllocStrategy, zero_data: bool) -> HirProgram {
    let malloc_arr = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::HeapOwned(Box::new(HirType::I32)),
        HirExprKind::MallocArray(axle_hir::HirMallocArray {
            elem: HirType::I32,
            count: Box::new(int(16)),
            strategy,
            runtime_check: MallocRuntimeCheck::None,
            zero_data,
            supersedes: None,
            confinement: Default::default(),
        }),
    );
    let f = HirFunction {
        name: "mk".into(),
        return_type: HirType::Unit,
        body: HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Expression(malloc_arr),
                Span::dummy(),
            )],
            Span::dummy(),
        ),
        span: Span::dummy(),
        ..Default::default()
    };
    let mut hir = HirProgram::new();
    hir.push_function(f);
    hir
}

/// A `malloc<T>(count)` sema placed in the frame is an entry-block slot and
/// never a call to the allocator: the frame reclaims it, so nothing frees it.
#[test]
fn malloc_array_stack_tier_lowers_to_an_entry_slot_and_no_allocator_call() {
    let hir = frame_buffer_program(HirAllocStrategy::StackAlloca, false);
    let ctx = Context::new();
    let module = compile_hir_to_module(&hir, &ctx, "t").unwrap();
    module.verify().unwrap();
    let ir = module.ir_text();
    assert!(
        ir.lines().any(|l| l.contains(" = alloca ")),
        "a frame buffer is an alloca — IR was:\n{ir}",
    );
    assert!(
        !ir.contains("@malloc"),
        "a frame buffer must not reach the allocator — IR was:\n{ir}",
    );
}

/// The frame slot honours no zeroing: sema stamps it only for plain scalars, so
/// a request for one is drift and is refused rather than silently ignored.
#[test]
fn malloc_array_stack_tier_refuses_a_zeroed_region() {
    let hir = frame_buffer_program(HirAllocStrategy::StackAlloca, true);
    let ctx = Context::new();
    assert!(compile_hir_to_module(&hir, &ctx, "t").is_err());
}

/// `malloc<T>(count)` prepends a 16-byte `[ capacity | length ]`
/// header: for a const `malloc<i32>(16)` the byte size folds to
/// `16 * 4 + 16 = 80`, and the returned pointer is the user offset
/// past the header (`arr.hdr.user.gep`). Locks the layout the free
/// path and the (future) bounds guard depend on.
#[test]
fn malloc_array_writes_capacity_length_header() {
    let malloc_arr = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::HeapOwned(Box::new(HirType::I32)),
        HirExprKind::MallocArray(axle_hir::HirMallocArray {
            elem: HirType::I32,
            count: Box::new(int(16)),
            strategy: HirAllocStrategy::LibcMalloc,
            runtime_check: MallocRuntimeCheck::None,
            zero_data: false,
            supersedes: None,
            confinement: Default::default(),
        }),
    );
    let f = HirFunction {
        name: "mk".into(),
        return_type: HirType::HeapOwned(Box::new(HirType::I32)),
        body: HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Return(Some(malloc_arr)),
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
    // User pointer at `base + 16`, capacity + length slots at `-16` / `-8`, each
    // storing the count `16`. The malloc byte size is `16*4 + 16 = 80`; its exact
    // IR form (folded literal or `ptrtoint` size constexpr) is the optimiser's, so
    // the proof is the header writes and the returned offset pointer.
    assert!(
        ir.contains("arr.hdr.cap.gep") && ir.contains("arr.hdr.len.gep"),
        "capacity and length slots must be GEP'd off the user pointer — IR was:\n{}",
        ir,
    );
    assert!(
        ir.matches("store i64 16,").count() >= 2 && ir.contains("80"),
        "both header slots store the count (16) and the request is 80 bytes — IR was:\n{}",
        ir,
    );
    assert!(
        ir.contains("ret ptr %arr.hdr.user.gep"),
        "malloc<T>(count) must return the post-header user pointer — IR was:\n{}",
        ir,
    );
}

/// Regression (heap corruption): a dynamic-count `malloc<T>(n)` must
/// size the buffer with the checked-arithmetic intrinsics
/// (`@llvm.umul.with.overflow.i64` / `@llvm.uadd.with.overflow.i64`) and
/// trap on overflow. A bare `mul`/`add` would wrap a large runtime `n` to
/// an undersized allocation while the header records the full count, so
/// every later indexed write runs past the allocation. Codegen emits the
/// guard whenever the count is not a folded constant.
#[test]
fn malloc_array_dynamic_count_emits_overflow_guard() {
    use axle_hir::{HirParameter, ParamId};
    let count = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::Param(ParamId::new(0)),
    );
    let malloc_arr = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::HeapOwned(Box::new(HirType::I32)),
        HirExprKind::MallocArray(axle_hir::HirMallocArray {
            elem: HirType::I32,
            count: Box::new(count),
            strategy: HirAllocStrategy::LibcMalloc,
            // A runtime count: sema stamps `RequireNonNegative`.
            runtime_check: MallocRuntimeCheck::RequireNonNegative,
            zero_data: false,
            supersedes: None,
            confinement: Default::default(),
        }),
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
                HirStmtKind::Return(Some(malloc_arr)),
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
        ir.contains("llvm.umul.with.overflow.i64") && ir.contains("llvm.uadd.with.overflow.i64"),
        "dynamic malloc<T>(n) must size via the checked-overflow intrinsics — IR was:\n{}",
        ir,
    );
    assert!(
        ir.contains("arr.size.ovf.panic"),
        "the overflow must branch to the abort guard — IR was:\n{}",
        ir,
    );
}

/// Regression (deallocator mismatch): a `malloc<T>(N)` whose
/// sema-stamped strategy is `HugeAlloc` must allocate through
/// `__axle_runtime_huge_alloc`, NOT libc `@malloc`. Sema pairs a huge
/// allocation with `__axle_runtime_huge_free` (`munmap` on Linux) at
/// scope exit; allocating it with libc malloc would munmap a malloc'd
/// pointer — silent heap corruption. Codegen reads the stamped tier.
#[test]
fn malloc_array_huge_strategy_uses_huge_allocator() {
    // `i64[300_000]` = 2.4 MiB > HUGE_PAGE_MIN_BYTES (2 MiB), so sema's
    // `decide_malloc_array` stamps `HugeAlloc`. The test sets it
    // explicitly (it bypasses the sema pass) to isolate codegen.
    let malloc_arr = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::HeapOwned(Box::new(HirType::I64)),
        HirExprKind::MallocArray(axle_hir::HirMallocArray {
            elem: HirType::I64,
            count: Box::new(int(300_000)),
            strategy: HirAllocStrategy::HugeAlloc,
            runtime_check: MallocRuntimeCheck::None,
            zero_data: false,
            supersedes: None,
            confinement: Default::default(),
        }),
    );
    let f = HirFunction {
        name: "mk".into(),
        return_type: HirType::HeapOwned(Box::new(HirType::I64)),
        body: HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Return(Some(malloc_arr)),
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
        ir.contains(symbol::HUGE_ALLOC),
        "HugeAlloc malloc<T>(N) must call __axle_runtime_huge_alloc — IR was:\n{}",
        ir,
    );
    assert!(
        !ir.contains("@malloc("),
        "HugeAlloc malloc<T>(N) must NOT route through libc @malloc — IR was:\n{}",
        ir,
    );
}

/// A small `malloc<T>(N)` stamped `LibcMalloc` keeps the libc path —
/// the huge route is reserved for the stamped huge tier so it can't
/// munmap a small libc allocation.
#[test]
fn malloc_array_libc_strategy_uses_libc_malloc() {
    let malloc_arr = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::HeapOwned(Box::new(HirType::I32)),
        HirExprKind::MallocArray(axle_hir::HirMallocArray {
            elem: HirType::I32,
            count: Box::new(int(8)),
            strategy: HirAllocStrategy::LibcMalloc,
            runtime_check: MallocRuntimeCheck::None,
            zero_data: false,
            supersedes: None,
            confinement: Default::default(),
        }),
    );
    let f = HirFunction {
        name: "mk".into(),
        return_type: HirType::HeapOwned(Box::new(HirType::I32)),
        body: HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Return(Some(malloc_arr)),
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
        ir.contains("@malloc"),
        "LibcMalloc malloc<T>(N) must call libc @malloc — IR was:\n{}",
        ir,
    );
    assert!(
        !ir.contains(symbol::HUGE_ALLOC),
        "LibcMalloc malloc<T>(N) must NOT route through the huge allocator — IR was:\n{}",
        ir,
    );
}

/// Regression: indexing an `Array<T, N>` must emit a two-index
/// GEP `[0, i]` on the array type as the source, not `[0, i]`
/// on a scalar — a try-shape-else-try-other-shape path would
/// be type-unsafe.
#[test]
fn index_array_uses_two_index_gep() {
    use axle_hir::{ArraySize, HirIndexExpr};
    let arr_ty = HirType::Array {
        elem: Box::new(HirType::I32),
        size: ArraySize::Static(4),
    };
    let arr_init = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        arr_ty.clone(),
        HirExprKind::ArrayInit(vec![int(10), int(20), int(30), int(40)]),
    );
    let ix = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::Index(HirIndexExpr {
            receiver: Box::new(arr_init),
            idx: Box::new(int(2)),
            idx_signedness: IndexSignedness::default(),
            check: BoundsCheckPolicy::default(),
            // The stamp sema writes for a static `i32[4]` receiver: codegen's
            // guard reads this and nothing else, so a fixture left at the default
            // would be testing an unguarded access.
            len_source: HirLenSource::Const(4),
            bytes: AccessBytes::default(),
        }),
    );
    let f = HirFunction {
        name: "g".into(),
        return_type: HirType::I32,
        body: HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Return(Some(ix)), Span::dummy())],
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
    // The two-index GEP must appear against a `[N x T]` source.
    assert!(
        ir.contains("getelementptr inbounds [4 x i32]"),
        "Array index must GEP through the [N x T] source type — IR was:\n{}",
        ir,
    );
}

/// Build `fn g(i : i32) : i32 { return arr[i]; }` over a static
/// `i32[4]` with the given bounds policy and return the emitted IR.
/// The index is the opaque parameter `i` (not a literal) so the guard
/// compare survives as a real `icmp` rather than being constant-folded
/// at IR-build time. Codegen emits the guard purely from `check`, so
/// forcing the policy here isolates codegen from sema's elision.
#[cfg(test)]
fn static_index_ir(check: axle_hir::BoundsCheckPolicy) -> String {
    use axle_hir::{ArraySize, HirIndexExpr, HirParameter, ParamId};
    let arr_ty = HirType::Array {
        elem: Box::new(HirType::I32),
        size: ArraySize::Static(4),
    };
    let arr_init = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        arr_ty,
        HirExprKind::ArrayInit(vec![int(10), int(20), int(30), int(40)]),
    );
    let idx = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::Param(ParamId::new(0)),
    );
    let ix = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::Index(HirIndexExpr {
            receiver: Box::new(arr_init),
            idx: Box::new(idx),
            idx_signedness: IndexSignedness::default(),
            check,
            len_source: HirLenSource::Const(4),
            bytes: AccessBytes::default(),
        }),
    );
    let f = HirFunction {
        name: "g".into(),
        params: vec![HirParameter {
            id: ParamId::new(0),
            name: "i".into(),
            ty: HirType::I32,
            ..Default::default()
        }],
        return_type: HirType::I32,
        body: HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Return(Some(ix)), Span::dummy())],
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

/// A `Checked` index on a statically-sized array emits the `icmp uge`
/// bounds compare and the `axle_panic_oob` trap before the GEP.
#[test]
fn checked_static_index_emits_bounds_guard() {
    let ir = static_index_ir(BoundsCheckPolicy::Checked);
    assert!(
        ir.contains("icmp uge"),
        "Checked static index must emit an unsigned bounds compare — IR:\n{}",
        ir,
    );
    assert!(
        ir.contains("@axle_panic_oob"),
        "Checked static index must call axle_panic_oob on failure — IR:\n{}",
        ir,
    );
}

/// An `Elided` index emits no guard — the bare GEP only.
#[test]
fn elided_static_index_has_no_bounds_guard() {
    let ir = static_index_ir(BoundsCheckPolicy::Elided);
    assert!(
        !ir.contains("@axle_panic_oob"),
        "Elided index must not emit a bounds trap — IR:\n{}",
        ir,
    );
    assert!(
        ir.contains("getelementptr inbounds [4 x i32]"),
        "Elided index must still GEP through the [N x T] source — IR:\n{}",
        ir,
    );
}

/// Two indexes into the same heap-pointer-typed local in the
/// same block must share a single `heap.ptr.load` — the per-block
/// cache collapses the second reload. Regression guard: a naive
/// implementation re-emits `load ptr, ptr %slot` per access,
/// which is what we measure here.
#[test]
fn heap_ptr_load_is_cached_within_block() {
    use axle_hir::{HirIndexExpr, LocalId};

    // fn sum2() : i32 { let arr : owned<i32> = malloc<i32>(2); return arr[0] + arr[1]; }
    // `malloc<T>` returns `HeapOwned<T>`, a heap-pointer wrapper, so each access
    // goes through `heap_pointer_payload`.
    let arr_ty = HirType::HeapOwned(Box::new(HirType::I32));
    let arr_local = LocalId::new(0);
    let alloc = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        arr_ty.clone(),
        HirExprKind::MallocArray(axle_hir::HirMallocArray {
            elem: HirType::I32,
            count: Box::new(int(2)),
            strategy: HirAllocStrategy::LibcMalloc,
            runtime_check: MallocRuntimeCheck::None,
            zero_data: false,
            supersedes: None,
            confinement: Default::default(),
        }),
    );
    let read = |i: i64| -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Index(HirIndexExpr {
                receiver: Box::new(HirExpr::new(
                    HirNodeId::new(0),
                    Span::dummy(),
                    arr_ty.clone(),
                    HirExprKind::Local(arr_local),
                )),
                idx: Box::new(int(i128::from(i))),
                idx_signedness: IndexSignedness::default(),
                check: BoundsCheckPolicy::default(),
                // `malloc<i32>(2)`: lowering sees no `Array` marker on the
                // `HeapOwned` type, and the `len_source` analysis folds in the
                // declaring local's `static_buf_count` — which is this 2.
                len_source: HirLenSource::Const(2),
                bytes: AccessBytes::default(),
            }),
        )
    };
    let sum = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::ArithBinary(axle_hir::HirArithBinary {
            div: Default::default(),
            signedness: ScalarSignedness::default(),
            op: ArithOp::Add,
            lhs: Box::new(read(0)),
            rhs: Box::new(read(1)),
            unified_ty: HirType::I32,
            exactness: Default::default(),
        }),
    );
    let stmts = vec![
        HirStmt::new(
            HirStmtKind::VariableDecl(axle_hir::HirVariableDecl {
                local: arr_local,
                name: "arr".into(),
                ty: arr_ty.clone(),
                init: Some(alloc),
                mutability: Mutability::Mutable,
            }),
            Span::dummy(),
        ),
        HirStmt::new(HirStmtKind::Return(Some(sum)), Span::dummy()),
    ];
    let f = HirFunction {
        name: "sum2".into(),
        return_type: HirType::I32,
        body: HirBlock::new(stmts, Span::dummy()),
        span: Span::dummy(),
        ..Default::default()
    };
    let mut hir = HirProgram::new();
    hir.push_function(f);
    let ctx = Context::new();
    let module = compile_hir_to_module(&hir, &ctx, "t").unwrap();
    module.verify().unwrap();
    let ir = module.ir_text();
    // Count actual load *instructions*, not SSA-name references —
    // `%heap.ptr.load = load …` (definition) vs `…, ptr %heap.ptr.load`
    // (use site). The cache wins when there's at most one definition.
    let load_defs = ir
        .lines()
        .filter(|l| l.contains("%heap.ptr.load") && l.contains("= load"))
        .count();
    assert!(
        load_defs <= 1,
        "two indexes into the same local in one block should collapse to a single heap.ptr.load definition (got {load_defs}) — IR was:\n{}",
        ir,
    );
}

/// A `Checked` index on a **dynamic** array `T[]` must read the runtime
/// `length` from the `[ capacity | length ]` header (a flat `[i]` GEP on
/// the loaded heap pointer) and compare against it, not a compile-time
/// constant. This is the most delicate safety path: the header load plus a
/// flat GEP on a loaded pointer.
#[test]
fn checked_dynamic_index_reads_header_length() {
    // fn g(arr : i32[], i : i32) : i32 { return arr[i]; }
    let arr_ty = HirType::Array {
        elem: Box::new(HirType::I32),
        size: ArraySize::Dynamic,
    };
    let recv = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        arr_ty.clone(),
        HirExprKind::Param(ParamId::new(0)),
    );
    let idx = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::Param(ParamId::new(1)),
    );
    let ix = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::Index(HirIndexExpr {
            receiver: Box::new(recv),
            idx: Box::new(idx),
            idx_signedness: IndexSignedness::default(),
            check: BoundsCheckPolicy::Checked,
            // A dynamic `i32[]` parameter: its count lives in the
            // `[capacity | length]` header, which is what this test asserts is
            // loaded.
            len_source: HirLenSource::Header,
            bytes: AccessBytes::default(),
        }),
    );
    let f = HirFunction {
        name: "g".into(),
        params: vec![
            HirParameter {
                id: ParamId::new(0),
                name: "arr".into(),
                ty: arr_ty,
                ..Default::default()
            },
            HirParameter {
                id: ParamId::new(1),
                name: "i".into(),
                ty: HirType::I32,
                ..Default::default()
            },
        ],
        return_type: HirType::I32,
        body: HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Return(Some(ix)), Span::dummy())],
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
    // The header length load feeds the guard compare; the GEP through the
    // element type is flat (`getelementptr inbounds i32`), never `[N x …]`.
    assert!(
        ir.contains("idx.len.gep") && ir.contains("icmp uge"),
        "dynamic Checked index must load the header length and compare — IR:\n{}",
        ir,
    );
    assert!(
        ir.contains("@axle_panic_oob"),
        "dynamic Checked index must trap through axle_panic_oob — IR:\n{}",
        ir,
    );
}

/// A heap-pointer local whose element count sema resolved to a constant
/// (`malloc<T>(N)` with const `N` — `var_decl::check` stamps
/// `HirLocal::static_buf_count`, `hir_analyses::len_source` folds it into the
/// access as [`axle_hir::HirLenSource::Const`]) must GEP through a synthesised
/// typed `[N x elem]` source (`[0, i]`), not the flat scalar `[i]` shape —
/// that's what preserves the static size info for SCEV.
#[test]
fn test_gep_const_len_source_uses_typed_two_index_gep() {
    let ir = const_count_buffer_ir(HirLenSource::Const(8));
    assert!(
        ir.contains("getelementptr inbounds [8 x i32]"),
        "a Const length source must GEP through the typed [N x elem] source — IR:\n{}",
        ir,
    );
}

/// The other half of the same field read, and the reason it is one field: the
/// **same** local, still carrying `static_buf_count: Some(8)`, but with the
/// access stamped [`axle_hir::HirLenSource::Header`] — the state
/// `hir_analyses::len_source` produces for a re-bound buffer, whose first
/// buffer's count no longer describes the one being indexed.
///
/// The guard then loads the header, and the GEP must stride flat. A typed
/// `[8 x i32]` `inbounds` GEP paired with a header-length guard is not a
/// conservative mismatch — it is undefined behaviour where the buffer is
/// smaller than 8, which is precisely the case the re-bind opened.
#[test]
fn test_gep_header_len_source_uses_flat_gep_despite_static_buf_count() {
    let ir = const_count_buffer_ir(HirLenSource::Header);
    assert!(
        !ir.contains("getelementptr inbounds [8 x i32]"),
        "a Header length source must not resurrect the typed [N x elem] GEP — IR:\n{}",
        ir,
    );
    assert!(
        ir.contains("getelementptr inbounds i32"),
        "a Header length source must stride flat through the element type — IR:\n{}",
        ir,
    );
}

/// `let arr = malloc<i32>(8); return arr[3];` with the access's length source
/// under test and the declaring local carrying `static_buf_count: Some(8)`
/// throughout — so the two cases differ in the stamped field alone. Returns the
/// emitted module IR.
fn const_count_buffer_ir(len_source: axle_hir::HirLenSource) -> String {
    use axle_hir::{HirIndexExpr, HirLocal, LocalId};
    let arr_ty = HirType::HeapOwned(Box::new(HirType::I32));
    let arr_local = LocalId::new(0);
    let alloc = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        arr_ty.clone(),
        HirExprKind::MallocArray(axle_hir::HirMallocArray {
            elem: HirType::I32,
            count: Box::new(int(8)),
            strategy: HirAllocStrategy::LibcMalloc,
            runtime_check: MallocRuntimeCheck::None,
            zero_data: false,
            supersedes: None,
            confinement: Default::default(),
        }),
    );
    let read = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::Index(HirIndexExpr {
            receiver: Box::new(HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                arr_ty.clone(),
                HirExprKind::Local(arr_local),
            )),
            idx: Box::new(int(3)),
            idx_signedness: IndexSignedness::default(),
            check: BoundsCheckPolicy::Elided,
            len_source,
            bytes: AccessBytes::default(),
        }),
    );
    let stmts = vec![
        HirStmt::new(
            HirStmtKind::VariableDecl(axle_hir::HirVariableDecl {
                local: arr_local,
                name: "arr".into(),
                ty: arr_ty.clone(),
                init: Some(alloc),
                mutability: Mutability::Mutable,
            }),
            Span::dummy(),
        ),
        HirStmt::new(HirStmtKind::Return(Some(read)), Span::dummy()),
    ];
    let f = HirFunction {
        name: "g".into(),
        return_type: HirType::I32,
        // Mirror what sema's `var_decl::check` stamps: a const-count
        // `malloc<i32>(8)` carries `static_buf_count: Some(8)`.
        locals: vec![HirLocal {
            id: arr_local,
            name: "arr".into(),
            ty: arr_ty,
            static_buf_count: Some(8),
            ..Default::default()
        }],
        body: HirBlock::new(stmts, Span::dummy()),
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

/// `IndexSignedness::KnownNonNeg` (sema-stamped on a provably
/// non-negative index) must widen the index with `zext`, not `sext`, so
/// SCEV / IndVarSimplify see the canonical unsigned induction shape. All
/// other index tests use the default `Signed`, so this is the only
/// coverage of the stamped `KnownNonNeg` field on the codegen side.
#[test]
fn known_nonneg_index_widens_with_zext() {
    let arr_ty = HirType::Array {
        elem: Box::new(HirType::I32),
        size: ArraySize::Static(4),
    };
    let arr_init = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        arr_ty.clone(),
        HirExprKind::ArrayInit(vec![int(10), int(20), int(30), int(40)]),
    );
    // Opaque `i32` param so the extension survives the constant folder.
    let idx = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::Param(ParamId::new(0)),
    );
    let ix = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::Index(HirIndexExpr {
            receiver: Box::new(arr_init),
            idx: Box::new(idx),
            idx_signedness: IndexSignedness::KnownNonNeg,
            check: BoundsCheckPolicy::Elided,
            len_source: HirLenSource::Unknown,
            bytes: AccessBytes::default(),
        }),
    );
    let f = HirFunction {
        name: "g".into(),
        params: vec![HirParameter {
            id: ParamId::new(0),
            name: "i".into(),
            ty: HirType::I32,
            ..Default::default()
        }],
        return_type: HirType::I32,
        body: HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Return(Some(ix)), Span::dummy())],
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
        ir.contains("zext i32"),
        "KnownNonNeg index must widen with zext — IR:\n{}",
        ir,
    );
    assert!(
        !ir.contains("sext i32"),
        "KnownNonNeg index must NOT use sext — IR:\n{}",
        ir,
    );
}

/// Build `fn f()` whose body declares `arr : owned<string> = malloc<string>(2)`,
/// then a `ReclaimSlot { place: arr[0], cleanup }` statement, then returns.
/// Returns the emitted IR. Isolates the `mem/reclaim_slot` lowering: sema
/// stamps the disposition (CONV-001); this drives it directly.
#[cfg(test)]
fn reclaim_slot_ir(cleanup: axle_hir::ArrayElementCleanup) -> String {
    use axle_hir::{HirIndexExpr, HirVariableDecl, LocalId};
    let arr_ty = HirType::HeapOwned(Box::new(HirType::String));
    let arr_local = LocalId::new(0);
    let alloc = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        arr_ty.clone(),
        HirExprKind::MallocArray(axle_hir::HirMallocArray {
            elem: HirType::String,
            count: Box::new(int(2)),
            strategy: HirAllocStrategy::LibcMalloc,
            runtime_check: MallocRuntimeCheck::None,
            zero_data: true,
            supersedes: None,
            confinement: Default::default(),
        }),
    );
    let place = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::String,
        HirExprKind::Index(HirIndexExpr {
            receiver: Box::new(HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                arr_ty.clone(),
                HirExprKind::Local(arr_local),
            )),
            idx: Box::new(int(0)),
            idx_signedness: IndexSignedness::default(),
            check: BoundsCheckPolicy::Elided,
            len_source: HirLenSource::Unknown,
            bytes: AccessBytes::default(),
        }),
    );
    let stmts = vec![
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: arr_local,
                name: "arr".into(),
                ty: arr_ty,
                init: Some(alloc),
                mutability: Mutability::Mutable,
            }),
            Span::dummy(),
        ),
        HirStmt::new(HirStmtKind::ReclaimSlot { place, cleanup }, Span::dummy()),
        HirStmt::new(HirStmtKind::Return(None), Span::dummy()),
    ];
    let f = HirFunction {
        name: "f".into(),
        return_type: HirType::Unit,
        body: HirBlock::new(stmts, Span::dummy()),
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

/// A `FreeString` disposition emits the null-guarded single-slot reclaim:
/// a `reclaim.is_null` test branching to `reclaim.cleanup` (which calls the
/// string free) / `reclaim.cont`, and the builder must continue at
/// `reclaim.cont` so the following return lowers into a live block (the
/// module `verify()` inside the harness is the proof of that exit invariant).
#[test]
fn reclaim_slot_free_string_emits_null_guarded_cleanup() {
    let ir = reclaim_slot_ir(ArrayElementCleanup::FreeString);
    assert!(
        ir.contains("reclaim.is_null")
            && ir.contains("reclaim.cleanup")
            && ir.contains("reclaim.cont"),
        "FreeString reclaim must emit the null-guarded cleanup diamond — IR:\n{}",
        ir,
    );
    assert!(
        ir.contains(symbol::STRING_FREE),
        "FreeString reclaim must call the string free shim — IR:\n{}",
        ir,
    );
}

/// A `None` disposition emits no reclaim control flow at all — sema never
/// stamps a `ReclaimSlot` for a POD element, and the lowering guards
/// defensively by returning before it even loads the slot.
#[test]
fn reclaim_slot_none_emits_no_control_flow() {
    let ir = reclaim_slot_ir(ArrayElementCleanup::None);
    assert!(
        !ir.contains("reclaim."),
        "None reclaim must emit no cleanup/cont blocks — IR:\n{}",
        ir,
    );
}

/// Field access at index 0 must NOT emit a `getelementptr` at all — the
/// per-block GEP cache (`cached_struct_field_gep`) special-cases index 0
/// as the identity mapping (a struct's field 0 sits at its base address),
/// so `obj.x` returns the receiver pointer directly. This is the twin of
/// [`field_access_nonzero_index_emits_struct_gep`]; together they lock
/// the field-index-0 fast path from silently regressing into an
/// always-GEP shape.
#[test]
fn field_access_zero_index_skips_gep() {
    let ir = compile_field_access_ir(3, 0);
    assert!(
        !ir.contains("f.0 ="),
        "field index 0 must be the identity (receiver == field-0 address), no `f.0` GEP — IR:\n{}",
        ir,
    );
    assert!(
        ir.contains("%f.load = load i32, ptr %recv.tmp"),
        "field index 0 must load directly off the receiver pointer, no intermediate GEP — IR:\n{}",
        ir,
    );
}

/// Field access at a non-zero index must emit an exact
/// `getelementptr inbounds %T.Point3, ptr %recv.tmp, i32 0, i32 <index>`
/// against the struct's own field index — not index 0, and not the
/// receiver's raw pointer. A regression that always read index 0 (or
/// forgot the class's `__type_id` header shift) would read the wrong
/// field's bytes silently; this locks the exact index in the emitted
/// GEP text.
#[test]
fn field_access_nonzero_index_emits_struct_gep() {
    let ir = compile_field_access_ir(3, 2);
    assert!(
        ir.contains("%f.2 = getelementptr inbounds nuw %T.Point3, ptr %recv.tmp, i32 0, i32 2"),
        "field index 2 must GEP field 2 of %T.Point3 off the receiver — IR:\n{}",
        ir,
    );
    assert!(
        ir.contains("%f.load = load i32, ptr %f.2"),
        "field index 2 must load through the field-2 GEP, not the receiver directly — IR:\n{}",
        ir,
    );
}

/// Build `struct Point3 { f0, f1, f2 : i32 }`, spill the struct-init
/// receiver to a pointer (`recv.tmp`, the by-value receiver spill every
/// field read goes through), and return `fn f() : i32 { return
/// <spilled receiver>.field[index]; }`'s IR text. `field_count` and
/// `index` are parameterised so both the identity fast path (index 0)
/// and the real-GEP path (index > 0) share one builder.
fn compile_field_access_ir(field_count: usize, index: u32) -> String {
    let fields: Vec<HirField> = (0..field_count)
        .map(|i| HirField {
            name: format!("f{i}"),
            ty: HirType::I32,
            span: Span::dummy(),
            visibility: Visibility::Public,
        })
        .collect();
    let mut hir = HirProgram::new();
    let point_id = hir.add_type(HirTypeDef::Struct {
        name: "Point3".into(),
        fields,
        implements: vec![],
        methods: vec![],
        span: Span::dummy(),
        type_params: Vec::new(),
        type_args: Vec::new(),
        template_id: None,
    });
    let inits: Vec<HirFieldInit> = (0..field_count)
        .map(|i| HirFieldInit {
            index: i as u32,
            value: int((i as i128 + 1) * 10),
            span: Span::dummy(),
        })
        .collect();
    let init = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::User(point_id),
        HirExprKind::StructInit(axle_hir::HirStructInit {
            ty: point_id,
            fields: inits,
            name_span: Span::dummy(),
        }),
    );
    let field_read = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::Field(axle_hir::HirFieldExpr {
            receiver: Box::new(init),
            index,
            origin: point_id,
            load_attrs: Default::default(),
            bytes: AccessBytes::default(),
        }),
    );
    let f = HirFunction {
        name: "f".into(),
        return_type: HirType::I32,
        body: HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Return(Some(field_read)),
                Span::dummy(),
            )],
            Span::dummy(),
        ),
        span: Span::dummy(),
        ..Default::default()
    };
    hir.push_function(f);
    let ctx = Context::new();
    let module = compile_hir_to_module(&hir, &ctx, "t").expect("field access must compile");
    module.verify().expect("emitted IR must verify");
    module.ir_text()
}

/// `obj?.field` (`safe_field`) over a nullable pointer-shaped field reads the
/// field only under a null test: the slot is pre-set to the answer for null,
/// the guarded block GEPs and loads into it, and the join reloads it.
///
/// The labels are checked, but they are not the claim — a lowering that
/// collapsed the guard and loaded unconditionally could keep every one of
/// them. The claim is positional: the load is emitted *after* the branch, so
/// it is reached through the test rather than beside it, and dereferencing a
/// null receiver is unreachable.
#[test]
fn safe_field_reads_the_field_only_under_the_null_guard() {
    use axle_hir::{HirParameter, LoadAbiAttrs, ParamId};

    use crate::labels;

    let mut hir = HirProgram::new();
    let ptr_i32 = HirType::Ptr(Some(Box::new(HirType::I32)));
    let node_id = hir.add_type(HirTypeDef::Struct {
        name: "Node".into(),
        fields: vec![HirField {
            name: "next".into(),
            ty: ptr_i32.clone(),
            span: Span::dummy(),
            visibility: Visibility::Public,
        }],
        implements: vec![],
        methods: vec![],
        span: Span::dummy(),
        type_params: Vec::new(),
        type_args: Vec::new(),
        template_id: None,
    });
    let recv = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::Ptr(Some(Box::new(HirType::User(node_id)))),
        HirExprKind::Param(ParamId::new(0)),
    );
    let safe_read = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::Nullable(Box::new(ptr_i32.clone())),
        HirExprKind::SafeField(axle_hir::HirFieldExpr {
            receiver: Box::new(recv),
            index: 0,
            origin: node_id,
            load_attrs: LoadAbiAttrs::default(),
            bytes: AccessBytes::default(),
        }),
    );
    let f = HirFunction {
        name: "g".into(),
        params: vec![HirParameter {
            id: ParamId::new(0),
            name: "n".into(),
            ty: HirType::Ptr(Some(Box::new(HirType::User(node_id)))),
            ..Default::default()
        }],
        return_type: HirType::Nullable(Box::new(ptr_i32)),
        body: HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Return(Some(safe_read)),
                Span::dummy(),
            )],
            Span::dummy(),
        ),
        span: Span::dummy(),
        ..Default::default()
    };
    hir.push_function(f);
    let ctx = Context::new();
    let module = compile_hir_to_module(&hir, &ctx, "t").expect("safe_field must compile");
    module.verify().expect("emitted IR must verify");
    let ir = module.ir_text();
    for label in [
        labels::LL_SAFE_ISNULL,
        labels::LL_SAFE_LOAD,
        labels::LL_SAFE_MERGE,
    ] {
        assert!(
            ir.contains(label),
            "safe_field must emit the `{label}` block — IR:\n{}",
            ir,
        );
    }
    assert!(
        ir.contains("icmp eq ptr"),
        "safe_field must test the receiver against null — IR:\n{}",
        ir,
    );
    let branch = ir
        .find("br i1")
        .expect("the null guard emits a conditional branch");
    let load = ir
        .find(labels::LL_FIELD_LOAD)
        .expect("the field read emits a load");
    assert!(
        load > branch,
        "the field load must sit after the guard's branch, not beside it — IR:\n{}",
        ir,
    );
}

/// `?.` on a field whose type is a **value** lowers, and lowers into the
/// tagged pair.
///
/// `Nullable<T>` is the opaque pointer only over a pointer payload; over a
/// value one it is `{ i1 present, T }`, which is what the nullable ternary and
/// the `?.` method path already build. Refusing it here was a lowerer
/// declining a representation the rest of the compiler emits — so the
/// assertion is on the `insertvalue` that sets the present flag, not merely on
/// the absence of an error: a load stored raw into the slot would also compile,
/// and would answer a present `0` for every value.
#[test]
fn safe_field_on_a_value_field_builds_the_tagged_pair() {
    let mut hir = HirProgram::new();
    let node_id = hir.add_type(HirTypeDef::Struct {
        name: "Scalar".into(),
        fields: vec![HirField {
            name: "v".into(),
            ty: HirType::I32,
            span: Span::dummy(),
            visibility: Visibility::Public,
        }],
        implements: vec![],
        methods: vec![],
        span: Span::dummy(),
        type_params: Vec::new(),
        type_args: Vec::new(),
        template_id: None,
    });
    let recv = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::Ptr(Some(Box::new(HirType::User(node_id)))),
        HirExprKind::Param(ParamId::new(0)),
    );
    let safe_read = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::Nullable(Box::new(HirType::I32)),
        HirExprKind::SafeField(axle_hir::HirFieldExpr {
            receiver: Box::new(recv),
            index: 0,
            origin: node_id,
            load_attrs: LoadAbiAttrs::default(),
            bytes: AccessBytes::default(),
        }),
    );
    let f = HirFunction {
        name: "g".into(),
        params: vec![HirParameter {
            id: ParamId::new(0),
            name: "n".into(),
            ty: HirType::Ptr(Some(Box::new(HirType::User(node_id)))),
            ..Default::default()
        }],
        return_type: HirType::Nullable(Box::new(HirType::I32)),
        body: HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Return(Some(safe_read)),
                Span::dummy(),
            )],
            Span::dummy(),
        ),
        span: Span::dummy(),
        ..Default::default()
    };
    hir.push_function(f);
    let ctx = Context::new();
    let module =
        compile_hir_to_module(&hir, &ctx, "t").expect("safe_field on a value field lowers");
    let ir = module.ir_text();
    assert!(
        ir.contains("insertvalue"),
        "the loaded value must be wrapped as a present `{{ i1, T }}` — IR:\n{ir}"
    );
    assert!(
        ir.contains("{ i1, i32 }"),
        "the result slot must be the tagged pair, not a pointer — IR:\n{ir}"
    );
}

/// Error case (CONV-033): indexing a receiver that peels to no element
/// type (here a bare `i32`) must surface the
/// `index_receiver_not_indexable` internal error rather than panicking.
/// The receiver isn't a `Local` / `Param`, so it reaches the generic arm
/// of `receiver_base_ptr`, and `peel_indexable` returns `None`.
#[test]
fn index_non_indexable_receiver_is_internal_error() {
    use axle_hir::HirIndexExpr;
    let ix = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::Index(HirIndexExpr {
            // A bare `i32` value is not a pointer / array.
            receiver: Box::new(int(99)),
            idx: Box::new(int(0)),
            idx_signedness: IndexSignedness::default(),
            check: BoundsCheckPolicy::Elided,
            len_source: HirLenSource::Unknown,
            bytes: AccessBytes::default(),
        }),
    );
    let f = HirFunction {
        name: "g".into(),
        return_type: HirType::I32,
        body: HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Return(Some(ix)), Span::dummy())],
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
        "indexing a non-indexable receiver must surface an internal error, not panic",
    );
}

/// A struct literal's field is the third position where a value crosses into a
/// declared slot, after an annotated `let` and an assignment. It reconciles the
/// width against the **declaration**, and it reconciles nothing else — the
/// value's other shapes are already the ones the slot holds.
mod struct_init_field_slot {
    use super::*;

    /// `struct Wide { big : <field_ty> }` — one field, so the IR below has one
    /// store and nothing to attribute it to but this literal.
    fn wide_with(hir: &mut HirProgram, field_ty: HirType) -> axle_hir::TypeId {
        hir.add_type(HirTypeDef::Struct {
            name: "Wide".into(),
            fields: vec![HirField {
                name: "big".into(),
                ty: field_ty,
                span: Span::dummy(),
                visibility: Visibility::Public,
            }],
            implements: vec![],
            methods: vec![],
            span: Span::dummy(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
        })
    }

    /// An `i32` parameter — the initialiser shape the front end really produces
    /// for the narrower side. A literal would not do: sema gives a literal the
    /// slot's type outright (`coerce::into_slot`), so a hand-built literal
    /// would exercise the coercion against a case that never reaches it.
    fn i32_param() -> axle_hir::HirParameter {
        axle_hir::HirParameter {
            id: ParamId::new(0),
            name: "n".into(),
            ty: HirType::I32,
            ownership: OwnershipKind::Borrowed,
            span: Span::dummy(),
            slot_class: SlotClass::default(),
            abi_attrs: ParamAbiAttrs::default(),
            container_move: Default::default(),
            rc_convention: Default::default(),
            nullability: Default::default(),
        }
    }

    fn param_ref() -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Param(ParamId::new(0)),
        )
    }

    /// `fn f(n : i32) { Wide { big: <init> }; }`, lowered to IR text.
    ///
    /// Assembling at all is half of every assertion below: the kernel's checked
    /// store refuses a value whose shape is not the field's, so a module that
    /// comes back is one where the crossing was reconciled.
    fn module_ir(
        hir: &mut HirProgram,
        ty: axle_hir::TypeId,
        init: HirExpr,
        takes_n: bool,
    ) -> String {
        let lit = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::User(ty),
            HirExprKind::StructInit(axle_hir::HirStructInit {
                ty,
                fields: vec![HirFieldInit {
                    index: 0,
                    value: init,
                    span: Span::dummy(),
                }],
                name_span: Span::dummy(),
            }),
        );
        hir.push_function(HirFunction {
            name: "f".into(),
            params: if takes_n { vec![i32_param()] } else { vec![] },
            return_type: HirType::Unit,
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Expression(lit), Span::dummy())],
                Span::dummy(),
            ),
            span: Span::dummy(),
            ..Default::default()
        });
        let ctx = Context::new();
        let module = compile_hir_to_module(hir, &ctx, "t")
            .expect("a struct literal whose field crossing is reconciled assembles");
        module
            .verify()
            .expect("the reconciled store agrees with the slot LLVM was given");
        module.ir_text()
    }

    /// Assignability widens, so an `i32` expression is accepted for an `i64`
    /// field and nothing between sema and here changes its width. The `sext`
    /// says the width was reached by a conversion rather than by the field
    /// having been narrow all along.
    #[test]
    fn test_struct_init_narrower_field_value_is_widened_to_the_slot() {
        let mut hir = HirProgram::new();
        let ty = wide_with(&mut hir, HirType::I64);
        let ir = module_ir(&mut hir, ty, param_ref(), true);
        assert!(
            ir.contains("sext"),
            "an i32 initialiser must be widened to the i64 slot — IR was:\n{ir}",
        );
    }

    /// The half that keeps the widening from being a conversion that always
    /// fires: a field already at the initialiser's width is stored untouched.
    /// A guard that cannot tell the two cases apart certifies both.
    #[test]
    fn test_struct_init_matching_field_value_is_stored_unconverted() {
        let mut hir = HirProgram::new();
        let ty = wide_with(&mut hir, HirType::I32);
        let ir = module_ir(&mut hir, ty, param_ref(), true);
        assert!(
            !ir.contains("sext"),
            "an i32 initialiser in an i32 slot must not be converted — IR was:\n{ir}",
        );
    }

    /// An enum-typed field takes the value as it comes: a variant reference
    /// already carries the enum's own layout, so the store lands with no
    /// adaptation at this site. Asserting the *stored operand type* rather
    /// than an instruction is the point — the reconciliation this test denies
    /// the need for was an `insertvalue`, and it would fold to the same
    /// constant, so counting instructions could not tell the two apart.
    #[test]
    fn test_struct_init_enum_field_value_arrives_in_the_enum_layout() {
        let mut hir = HirProgram::new();
        let kind = hir.add_type(HirTypeDef::Enum {
            name: "Kind".into(),
            backing: HirType::I32,
            variants: vec![
                axle_hir::HirEnumVariant {
                    name: "None".into(),
                    fields: vec![],
                    discriminant: 0,
                    span: Span::dummy(),
                },
                axle_hir::HirEnumVariant {
                    name: "Quit".into(),
                    fields: vec![],
                    discriminant: 1,
                    span: Span::dummy(),
                },
            ],
            implements: vec![],
            methods: vec![],
            span: Span::dummy(),
        });
        let ty = wide_with(&mut hir, HirType::User(kind));
        let variant = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::User(kind),
            HirExprKind::ScopedPath {
                namespace: kind,
                name: "Quit".into(),
            },
        );
        let ir = module_ir(&mut hir, ty, variant, false);
        assert!(
            ir.contains("store %T.Kind"),
            "the enum field must be stored as %T.Kind, not as a bare tag — IR was:\n{ir}",
        );
        assert!(
            ir.contains("i32 1"),
            "the stored constant must carry the Quit discriminant — IR was:\n{ir}",
        );
    }
}

/// A buffer pointer stored into a binding whose slot is an inline array is
/// refused, not written.
///
/// Sema gives a `T[]` binding inline storage only when nothing in the body
/// re-binds it, so this store can only come from a promotion that scan missed.
/// Written through, it lands a pointer over the array's first elements while
/// every later read still addresses the inline array — the buffer leaks and the
/// reads see garbage. The refusal is what keeps a missed re-binding from
/// compiling into that.
#[test]
fn test_store_of_a_buffer_into_an_inline_array_slot_is_refused() {
    use axle_hir::{HirAssignExpr, HirLValue, HirLocal, HirMallocArray, HirVariableDecl, LocalId};

    use crate::error::{msg, CodegenError};

    let inline = HirType::Array {
        elem: Box::new(HirType::I32),
        size: ArraySize::Static(8),
    };
    let buffer = HirType::Array {
        elem: Box::new(HirType::I32),
        size: ArraySize::Dynamic,
    };
    let malloc = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        buffer,
        HirExprKind::MallocArray(HirMallocArray {
            elem: HirType::I32,
            count: Box::new(int(4)),
            strategy: HirAllocStrategy::LibcMalloc,
            runtime_check: MallocRuntimeCheck::None,
            zero_data: false,
            supersedes: None,
            confinement: Default::default(),
        }),
    );
    let rebind = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::Unit,
        HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Local(LocalId::new(0)),
            value: Box::new(malloc),
        }),
    );
    let f = HirFunction {
        name: "rebinds".into(),
        return_type: HirType::I32,
        locals: vec![HirLocal {
            id: LocalId::new(0),
            name: "a".into(),
            ty: inline.clone(),
            span: Span::dummy(),
            slot_class: SlotClass::Alloca,
            ..Default::default()
        }],
        body: HirBlock::new(
            vec![
                HirStmt::new(
                    HirStmtKind::VariableDecl(HirVariableDecl {
                        local: LocalId::new(0),
                        name: "a".into(),
                        ty: inline,
                        init: None,
                        mutability: Mutability::Mutable,
                    }),
                    Span::dummy(),
                ),
                HirStmt::new(HirStmtKind::Expression(rebind), Span::dummy()),
                HirStmt::new(HirStmtKind::Return(Some(int(0))), Span::dummy()),
            ],
            Span::dummy(),
        ),
        span: Span::dummy(),
        ..Default::default()
    };
    let mut hir = HirProgram::new();
    hir.push_function(f);
    let ctx = Context::new();
    let errs = compile_hir_to_module(&hir, &ctx, "t")
        .expect_err("a pointer stored into an inline array slot must not compile");
    assert!(
        errs.iter().any(|e| matches!(
            e,
            CodegenError::Internal { message } if message == msg::PROMOTED_ARRAY_SLOT_REBOUND
        )),
        "expected the promoted-array rebind refusal, got: {errs:?}"
    );
}
