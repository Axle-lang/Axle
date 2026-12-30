//! Integration tests for `mem/`: field reads/writes, index
//! reads/writes, struct init, malloc-array. Each test compiles a
//! tiny `HirProgram` with `compile_hir_to_module` and inspects
//! the produced LLVM IR.

use axle_common::abi::symbol;
use axle_common::{DataInit, Mutability, OwnershipKind};
use axle_diagnostics::Span;
use axle_hir_core::ids::{HirNodeId, ParamId};
use axle_hir_core::naming::Visibility;
use axle_hir_core::ops::ArithOp;
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::stamp::{PassId, Reason, Stamped};
use axle_hir_core::ty::{ArraySize, HirType, ScalarSignedness};
use axle_hir_core::verdict::{
    AccessBytes, ArrayCountCheck, ArrayCountProof, ArrayElementCleanup, BoundsCheckPolicy,
    HirAllocStrategy, HirLenSource, IndexSignedness, LoadAbiAttrs, ParamAbiAttrs, SlotClass,
};

use axle_hir::expr::{HirExpr, HirExprKind, HirFieldInit, HirIndexExpr};
use axle_hir::program::{HirField, HirFunction, HirParameter, HirProgram, HirTypeDef};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

use axle_codegen_llvm_kernel::ir::Context;

use crate::compile_hir_to_module;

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
        traits: vec![],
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
        HirExprKind::StructInit(axle_hir::expr::HirStructInit {
            ty: point_id,
            fields: vec![
                HirFieldInit {
                    index: FieldIndex::new(0),
                    value: int(1),
                    span: Span::dummy(),
                },
                HirFieldInit {
                    index: FieldIndex::new(1),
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
        HirExprKind::Field(axle_hir::expr::HirFieldExpr {
            receiver: Box::new(init),
            index: FieldIndex::new(0),
            origin: point_id,
            load_attrs: Default::default(),
            bytes: AccessBytes::default(),
            receiver_storage: Default::default(),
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

/// `new Box(7)` on a class with a constructor emits a call to `Box::__ctor`
/// after zero-init.
#[test]
fn heap_alloc_invokes_registered_constructor() {
    use axle_hir_core::naming;

    use axle_hir::program::HirParameter;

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
                body_keep: Default::default(),
                nullability: Default::default(),
                passing: Default::default(),
                ..Default::default()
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
                body_keep: Default::default(),
                nullability: Default::default(),
                passing: Default::default(),
                ..Default::default()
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
        HirExprKind::HeapAlloc(axle_hir::expr::HirAllocation {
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

/// `new T[count]` lowers to `@malloc`, not `alloca`: a stack slot returned
/// across a function boundary would be a use-after-free.
#[test]
fn new_array_lowers_to_heap_not_stack() {
    let new_array = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::HeapOwned(Box::new(HirType::I32)),
        HirExprKind::NewArray(axle_hir::expr::HirNewArray {
            elem: HirType::I32,
            count: Box::new(int(16)),
            strategy: HirAllocStrategy::LibcUnzeroed,
            // The stamp `alloc_routing` would give a positive literal count.
            count_proof: Box::new(ArrayCountProof {
                check: ArrayCountCheck::None,
                ..Default::default()
            }),
            data_init: DataInit::Unzeroed,
            supersedes: None,
            confinement: Default::default(),
        }),
    );
    let f = HirFunction {
        name: "mk".into(),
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
    };
    let mut hir = HirProgram::new();
    hir.push_function(f);
    let ctx = Context::new();
    let module = compile_hir_to_module(&hir, &ctx, "t").unwrap();
    module.verify().unwrap();
    let ir = module.ir_text();
    assert!(
        ir.contains("@malloc"),
        "new T[count] must call @malloc — IR was:\n{}",
        ir,
    );
    assert!(
        // The instruction, not the substring: a baked-in panic message
        // ("array allocation: out of memory") contains "alloca".
        !ir.lines().any(|l| l.contains(" = alloca ")),
        "new T[count] must not stack-alloca — IR was:\n{}",
        ir,
    );
}

/// A fixture program whose one function binds `new i32[16]` stamped `strategy`
/// to a local it never returns.
fn frame_buffer_program(strategy: HirAllocStrategy, data_init: DataInit) -> HirProgram {
    let new_array = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::HeapOwned(Box::new(HirType::I32)),
        HirExprKind::NewArray(axle_hir::expr::HirNewArray {
            elem: HirType::I32,
            count: Box::new(int(16)),
            strategy,
            count_proof: Box::new(ArrayCountProof {
                check: ArrayCountCheck::None,
                ..Default::default()
            }),
            data_init,
            supersedes: None,
            confinement: Default::default(),
        }),
    );
    let f = HirFunction {
        name: "mk".into(),
        return_type: HirType::Unit,
        body: HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Expression(new_array),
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

/// A `new T[count]` sema placed in the frame is an entry-block slot and
/// never a call to the allocator: the frame reclaims it, so nothing frees it.
#[test]
fn new_array_stack_tier_lowers_to_an_entry_slot_and_no_allocator_call() {
    let hir = frame_buffer_program(HirAllocStrategy::StackAlloca, DataInit::Unzeroed);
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

/// A frame slot asked to be zeroed (`new T[n]`) is cleared in place: one
/// `memset` over the entry-block slot, still no allocator call.
#[test]
fn new_array_stack_tier_zeroes_its_slot_in_place() {
    let hir = frame_buffer_program(HirAllocStrategy::StackAlloca, DataInit::Zeroed);
    let ctx = Context::new();
    let module = compile_hir_to_module(&hir, &ctx, "t").unwrap();
    module.verify().unwrap();
    let ir = module.ir_text();
    assert!(
        ir.contains("llvm.memset"),
        "a zeroed frame buffer is cleared by a memset — IR was:
{ir}",
    );
    assert!(
        !ir.contains("@malloc"),
        "a frame buffer must not reach the allocator — IR was:
{ir}",
    );
}

/// The slot of an unzeroed frame buffer is left as the frame had it: no clearing
/// is emitted for it.
#[test]
fn new_array_stack_tier_leaves_an_unzeroed_slot_alone() {
    let hir = frame_buffer_program(HirAllocStrategy::StackAlloca, DataInit::Unzeroed);
    let ctx = Context::new();
    let module = compile_hir_to_module(&hir, &ctx, "t").unwrap();
    assert!(!module.ir_text().contains("llvm.memset"));
}

/// `new T[count]` prepends a `[ capacity | length ]` header: for a constant
/// `new i32[16]` the size folds to `16 * 4 + 16 = 80` and the returned
/// pointer is the user offset past it (`arr.hdr.user.gep`). Locks the layout the
/// free path and the bounds guard depend on.
#[test]
fn new_array_writes_capacity_length_header() {
    let new_array = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::HeapOwned(Box::new(HirType::I32)),
        HirExprKind::NewArray(axle_hir::expr::HirNewArray {
            elem: HirType::I32,
            count: Box::new(int(16)),
            strategy: HirAllocStrategy::LibcUnzeroed,
            count_proof: Box::new(ArrayCountProof {
                check: ArrayCountCheck::None,
                ..Default::default()
            }),
            data_init: DataInit::Unzeroed,
            supersedes: None,
            confinement: Default::default(),
        }),
    );
    let f = HirFunction {
        name: "mk".into(),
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
    };
    let mut hir = HirProgram::new();
    hir.push_function(f);
    let ctx = Context::new();
    let module = compile_hir_to_module(&hir, &ctx, "t").unwrap();
    module.verify().unwrap();
    let ir = module.ir_text();
    // The malloc size's exact IR form (folded literal or `ptrtoint` constexpr)
    // is not the claim; the header writes and the offset pointer are.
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
        "new T[count] must return the post-header user pointer — IR was:\n{}",
        ir,
    );
}

/// A dynamic-count `new T[n]` sizes the buffer with the checked intrinsics
/// (`@llvm.umul.with.overflow.i64` / `@llvm.uadd.with.overflow.i64`) and traps on
/// overflow: a bare `mul`/`add` would wrap a large `n` into an undersized
/// allocation while the header records the full count.
#[test]
fn new_array_dynamic_count_emits_overflow_guard() {
    use axle_hir_core::ids::ParamId;

    use axle_hir::program::HirParameter;
    let count = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::Param(ParamId::new(0)),
    );
    let new_array = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::HeapOwned(Box::new(HirType::I32)),
        HirExprKind::NewArray(axle_hir::expr::HirNewArray {
            elem: HirType::I32,
            count: Box::new(count),
            strategy: HirAllocStrategy::LibcUnzeroed,
            // A runtime count: sema stamps `RequireNonNegative`.
            count_proof: Box::new(ArrayCountProof {
                check: ArrayCountCheck::RequireNonNegative,
                ..Default::default()
            }),
            data_init: DataInit::Unzeroed,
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
                HirStmtKind::Return(Some(new_array)),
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
        "dynamic new T[n] must size via the checked-overflow intrinsics — IR was:\n{}",
        ir,
    );
    assert!(
        ir.contains("arr.size.ovf.panic"),
        "the overflow must branch to the abort guard — IR was:\n{}",
        ir,
    );
}

/// A `new T[N]` stamped `HugeUnzeroed` allocates through
/// `__axle_runtime_huge_alloc`, not libc `@malloc`: its scope-exit free is
/// `__axle_runtime_huge_free` (`munmap` on Linux), which would unmap a malloc'd
/// pointer.
#[test]
fn new_array_huge_strategy_uses_huge_allocator() {
    // Above `HUGE_PAGE_MIN_BYTES`, so `decide_new_array` would stamp
    // `HugeUnzeroed`; set explicitly to isolate codegen.
    let new_array = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::HeapOwned(Box::new(HirType::I64)),
        HirExprKind::NewArray(axle_hir::expr::HirNewArray {
            elem: HirType::I64,
            count: Box::new(int(300_000)),
            strategy: HirAllocStrategy::HugeUnzeroed,
            count_proof: Box::new(ArrayCountProof {
                check: ArrayCountCheck::None,
                ..Default::default()
            }),
            data_init: DataInit::Unzeroed,
            supersedes: None,
            confinement: Default::default(),
        }),
    );
    let f = HirFunction {
        name: "mk".into(),
        return_type: HirType::HeapOwned(Box::new(HirType::I64)),
        body: HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Return(Some(new_array)),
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
        "HugeUnzeroed new T[N] must call __axle_runtime_huge_alloc — IR was:\n{}",
        ir,
    );
    assert!(
        !ir.contains("@malloc("),
        "HugeUnzeroed new T[N] must NOT route through libc @malloc — IR was:\n{}",
        ir,
    );
}

/// A small `new T[N]` stamped `LibcUnzeroed` keeps the libc path, so the huge
/// route cannot unmap a libc allocation.
#[test]
fn new_array_libc_strategy_uses_libc_malloc() {
    let new_array = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::HeapOwned(Box::new(HirType::I32)),
        HirExprKind::NewArray(axle_hir::expr::HirNewArray {
            elem: HirType::I32,
            count: Box::new(int(8)),
            strategy: HirAllocStrategy::LibcUnzeroed,
            count_proof: Box::new(ArrayCountProof {
                check: ArrayCountCheck::None,
                ..Default::default()
            }),
            data_init: DataInit::Unzeroed,
            supersedes: None,
            confinement: Default::default(),
        }),
    );
    let f = HirFunction {
        name: "mk".into(),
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
    };
    let mut hir = HirProgram::new();
    hir.push_function(f);
    let ctx = Context::new();
    let module = compile_hir_to_module(&hir, &ctx, "t").unwrap();
    module.verify().unwrap();
    let ir = module.ir_text();
    assert!(
        ir.contains("@malloc"),
        "LibcUnzeroed new T[N] must call libc @malloc — IR was:\n{}",
        ir,
    );
    assert!(
        !ir.contains(symbol::HUGE_ALLOC),
        "LibcUnzeroed new T[N] must NOT route through the huge allocator — IR was:\n{}",
        ir,
    );
}

/// Indexing an `Array<T, N>` emits a two-index GEP `[0, i]` with the array type
/// as source, not on a scalar.
#[test]
fn index_array_uses_two_index_gep() {
    use axle_hir_core::stamp::Stamped;
    use axle_hir_core::ty::ArraySize;

    use axle_hir::expr::HirIndexExpr;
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
            check: Stamped::conservative(BoundsCheckPolicy::Checked),
            // Sema's stamp for a static `i32[4]`; codegen's guard reads only this,
            // so the default would test an unguarded access.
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

/// Compiles `fn g(i : i32) : i32 { return arr[i]; }` over a static `i32[4]` under
/// the given bounds policy. The index is an opaque parameter so the guard compare
/// survives as an `icmp`; codegen emits the guard purely from `check`, which
/// isolates it from sema's elision.
#[cfg(test)]
fn static_index_ir(check: axle_hir_core::verdict::BoundsCheckPolicy) -> String {
    use axle_hir_core::ids::ParamId;
    use axle_hir_core::ty::ArraySize;

    use axle_hir::expr::HirIndexExpr;
    use axle_hir::program::HirParameter;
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
            check: Stamped::new(check, PassId::Lowering, Reason::SynthesisedInBounds),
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

/// Two indexes into the same heap-pointer local in one block share a single
/// `heap.ptr.load`: the per-block cache collapses the second reload.
#[test]
fn heap_ptr_load_is_cached_within_block() {
    use axle_hir_core::ids::LocalId;
    use axle_hir_core::stamp::Stamped;

    use axle_hir::expr::HirIndexExpr;

    // fn sum2() : i32 { let arr : owned<i32> = new i32[2]; return arr[0] + arr[1]; }
    // `new T[n]` returns `HeapOwned<T>`, a heap-pointer wrapper, so each access
    // goes through `cached_heap_pointer_payload`.
    let arr_ty = HirType::HeapOwned(Box::new(HirType::I32));
    let arr_local = LocalId::new(0);
    let alloc = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        arr_ty.clone(),
        HirExprKind::NewArray(axle_hir::expr::HirNewArray {
            elem: HirType::I32,
            count: Box::new(int(2)),
            strategy: HirAllocStrategy::LibcUnzeroed,
            count_proof: Box::new(ArrayCountProof {
                check: ArrayCountCheck::None,
                ..Default::default()
            }),
            data_init: DataInit::Unzeroed,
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
                check: Stamped::conservative(BoundsCheckPolicy::Checked),
                // `len_source` folds in the declaring local's `static_buf_count`,
                // here 2.
                len_source: HirLenSource::Const(2),
                bytes: AccessBytes::default(),
            }),
        )
    };
    let sum = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::ArithBinary(axle_hir::expr::HirArithBinary {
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
            HirStmtKind::VariableDecl(axle_hir::stmt::HirVariableDecl {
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
    // Count load *instructions* (`%heap.ptr.load = load …`), not uses of the name.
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

/// A `Checked` index on a **dynamic** `T[]` compares against the runtime
/// `length` read from the `[ capacity | length ]` header, through a flat `[i]`
/// GEP on the loaded heap pointer, never a compile-time constant.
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
            check: Stamped::conservative(BoundsCheckPolicy::Checked),
            // A dynamic `i32[]` parameter: its count lives in the header.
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

/// A heap-pointer local whose count sema resolved to a constant (`var_decl::check`
/// stamps `HirLocal::static_buf_count`, `hir_analyses::len_source` folds it into
/// the access as [`axle_hir_core::verdict::HirLenSource::Const`]) GEPs through a typed
/// `[N x elem]` source (`[0, i]`), not the flat `[i]`, which preserves the static
/// size for SCEV.
#[test]
fn test_gep_const_len_source_uses_typed_two_index_gep() {
    let ir = const_count_buffer_ir(HirLenSource::Const(8));
    assert!(
        ir.contains("getelementptr inbounds [8 x i32]"),
        "a Const length source must GEP through the typed [N x elem] source — IR:\n{}",
        ir,
    );
}

/// The other half: the **same** local carrying `static_buf_count: Some(8)`, with
/// the access stamped [`axle_hir_core::verdict::HirLenSource::Header`], as
/// `hir_analyses::len_source` produces for a re-bound buffer whose first count
/// does not describe the one indexed.
///
/// The guard loads the header and the GEP must stride flat: a typed `[8 x i32]`
/// `inbounds` GEP under a header-length guard is undefined behaviour wherever
/// the buffer is smaller than 8.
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

/// Compiles `let arr = new i32[8]; return arr[3];` with the access's length
/// source under test and `static_buf_count: Some(8)` throughout, so the two cases
/// differ in the stamped field alone.
fn const_count_buffer_ir(len_source: axle_hir_core::verdict::HirLenSource) -> String {
    use axle_hir_core::ids::LocalId;
    use axle_hir_core::stamp::Stamped;

    use axle_hir::expr::HirIndexExpr;
    use axle_hir::program::HirLocal;
    let arr_ty = HirType::HeapOwned(Box::new(HirType::I32));
    let arr_local = LocalId::new(0);
    let alloc = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        arr_ty.clone(),
        HirExprKind::NewArray(axle_hir::expr::HirNewArray {
            elem: HirType::I32,
            count: Box::new(int(8)),
            strategy: HirAllocStrategy::LibcUnzeroed,
            count_proof: Box::new(ArrayCountProof {
                check: ArrayCountCheck::None,
                ..Default::default()
            }),
            data_init: DataInit::Unzeroed,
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
            check: Stamped::synthesised_in_bounds(),
            len_source,
            bytes: AccessBytes::default(),
        }),
    );
    let stmts = vec![
        HirStmt::new(
            HirStmtKind::VariableDecl(axle_hir::stmt::HirVariableDecl {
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
        // As `var_decl::check` stamps a constant-count `new i32[8]`.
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

/// `IndexSignedness::KnownNonNeg` widens the index with `zext`, not `sext`, so
/// SCEV / IndVarSimplify see the canonical unsigned induction shape. The other
/// index tests use the default `Signed`.
#[test]
fn known_nonneg_index_widens_with_zext() {
    use axle_hir_core::stamp::Stamped;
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
    // An opaque param keeps the extension from folding.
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
            check: Stamped::synthesised_in_bounds(),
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

/// Compiles `fn f()` declaring `arr : owned<string> = new string[2]`, then a
/// `ReclaimSlot { place: arr[0], cleanup }`, then returning. Drives the
/// `mem/reclaim_slot` lowering directly with the disposition sema would stamp.
#[cfg(test)]
fn reclaim_slot_ir(cleanup: axle_hir_core::verdict::ArrayElementCleanup) -> String {
    use axle_hir_core::ids::LocalId;
    use axle_hir_core::stamp::Stamped;

    use axle_hir::expr::HirIndexExpr;
    use axle_hir::stmt::HirVariableDecl;
    let arr_ty = HirType::HeapOwned(Box::new(HirType::String));
    let arr_local = LocalId::new(0);
    let alloc = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        arr_ty.clone(),
        HirExprKind::NewArray(axle_hir::expr::HirNewArray {
            elem: HirType::String,
            count: Box::new(int(2)),
            strategy: HirAllocStrategy::LibcUnzeroed,
            count_proof: Box::new(ArrayCountProof {
                check: ArrayCountCheck::None,
                ..Default::default()
            }),
            data_init: DataInit::Zeroed,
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
            check: Stamped::synthesised_in_bounds(),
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

/// A `FreeString` disposition emits the null-guarded single-slot reclaim: a
/// `reclaim.is_null` test branching to `reclaim.cleanup` (the string free) or
/// `reclaim.cont`, where the builder continues so the following return lowers
/// into a live block (the harness's `verify()` proves that exit invariant).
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

/// A `None` disposition emits no reclaim control flow, not even a slot load.
#[test]
fn reclaim_slot_none_emits_no_control_flow() {
    let ir = reclaim_slot_ir(ArrayElementCleanup::None);
    assert!(
        !ir.contains("reclaim."),
        "None reclaim must emit no cleanup/cont blocks — IR:\n{}",
        ir,
    );
}

/// Field access at index 0 emits no `getelementptr`: `cached_struct_field_gep`
/// treats index 0 as the identity (a struct's field 0 sits at its base), so
/// `obj.x` returns the receiver pointer. Twin of
/// [`field_access_nonzero_index_emits_struct_gep`].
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

/// Field access at a non-zero index emits an exact
/// `getelementptr inbounds %T.Point3, ptr %recv.tmp, i32 0, i32 <index>` on the
/// struct's own field index; reading index 0, or forgetting the class's
/// `__type_id` header shift, would read the wrong field silently.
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

/// Compiles `struct Point3 { f0, f1, f2 : i32 }` with the struct-init receiver
/// spilled to `recv.tmp` and `fn f() : i32` returning `.field[index]`. Shared by
/// the identity path (index 0) and the real-GEP path (index > 0).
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
        traits: vec![],
        methods: vec![],
        span: Span::dummy(),
        type_params: Vec::new(),
        type_args: Vec::new(),
        template_id: None,
    });
    let inits: Vec<HirFieldInit> = (0..field_count)
        .map(|i| HirFieldInit {
            index: FieldIndex::at(i),
            value: int((i as i128 + 1) * 10),
            span: Span::dummy(),
        })
        .collect();
    let init = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::User(point_id),
        HirExprKind::StructInit(axle_hir::expr::HirStructInit {
            ty: point_id,
            fields: inits,
            name_span: Span::dummy(),
        }),
    );
    let field_read = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::Field(axle_hir::expr::HirFieldExpr {
            receiver: Box::new(init),
            index: FieldIndex::new(index),
            origin: point_id,
            load_attrs: Default::default(),
            bytes: AccessBytes::default(),
            receiver_storage: Default::default(),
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
/// field only under a null test: the slot is pre-set to the null answer, the
/// guarded block GEPs and loads into it, and the join reloads it.
///
/// The labels are not the claim, since a lowering that loaded unconditionally
/// could keep them all. The claim is positional: the load is emitted *after*
/// the branch, so dereferencing a null receiver is unreachable.
#[test]
fn safe_field_reads_the_field_only_under_the_null_guard() {
    use axle_hir_core::ids::ParamId;
    use axle_hir_core::verdict::LoadAbiAttrs;

    use axle_hir::program::HirParameter;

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
        traits: vec![],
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
        HirExprKind::SafeField(axle_hir::expr::HirFieldExpr {
            receiver: Box::new(recv),
            index: FieldIndex::new(0),
            origin: node_id,
            load_attrs: LoadAbiAttrs::default(),
            bytes: AccessBytes::default(),
            receiver_storage: Default::default(),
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

/// `?.` on a **value**-typed field lowers into the tagged pair.
///
/// `Nullable<T>` is the opaque pointer only over a pointer payload; over a value
/// it is `{ i1 present, T }`, as the nullable ternary and the `?.` method path
/// build it. The assertion is on the `insertvalue` that sets the present flag: a
/// load stored raw into the slot would also compile, and answer a present `0`
/// for every value.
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
        traits: vec![],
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
        HirExprKind::SafeField(axle_hir::expr::HirFieldExpr {
            receiver: Box::new(recv),
            index: FieldIndex::new(0),
            origin: node_id,
            load_attrs: LoadAbiAttrs::default(),
            bytes: AccessBytes::default(),
            receiver_storage: Default::default(),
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

/// The default `Signed` index widens with `sext`, so a negative index keeps its sign
/// into the 64-bit compare; `zext` is reserved for an index sema proved non-negative.
#[test]
fn test_index_signed_default_widens_with_sext_not_zext() {
    let ir = static_index_ir(BoundsCheckPolicy::Checked);
    assert!(
        ir.contains("sext i32"),
        "a signed index must widen with sext — IR:\n{ir}",
    );
    assert!(
        !ir.contains("zext i32"),
        "a signed index must not widen with zext — IR:\n{ir}",
    );
}

/// `unsafe` waives the guard: the access keeps its typed `inbounds` GEP and emits
/// neither a compare nor a trap, the author's signature standing in for both.
#[test]
fn test_index_waived_policy_emits_no_guard_and_keeps_typed_gep() {
    let ir = static_index_ir(BoundsCheckPolicy::Waived);
    assert!(
        !ir.contains("@axle_panic_oob") && !ir.contains("icmp uge"),
        "a waived index must emit no bounds compare or trap — IR:\n{ir}",
    );
    assert!(
        ir.contains("getelementptr inbounds [4 x i32]"),
        "a waived index must still GEP through the [N x T] source — IR:\n{ir}",
    );
}

/// A `Checked` index on a static array compares against the literal count the stamp
/// carries and reads no header: the constant is the bound, and a loaded length
/// would be a second source for the same buffer.
#[test]
fn test_index_checked_const_source_compares_against_the_literal_count() {
    let ir = static_index_ir(BoundsCheckPolicy::Checked);
    let compare = ir
        .lines()
        .find(|l| l.contains("icmp uge"))
        .expect("a checked index emits an unsigned bounds compare");
    assert!(
        compare.trim_end().ends_with(", 4"),
        "the compare must test against the literal count 4 — line: {compare}\nIR:\n{ir}",
    );
    assert!(
        !ir.contains(crate::labels::LL_IDX_LEN_GEP),
        "a constant length source must not read the header — IR:\n{ir}",
    );
}

/// The bounds guard is emitted before the `inbounds` GEP it justifies: the access
/// carries its in-bounds claim only once the compare that earns it sits ahead.
#[test]
fn test_index_checked_static_guard_precedes_the_inbounds_gep() {
    let ir = static_index_ir(BoundsCheckPolicy::Checked);
    let guard = ir
        .find("icmp uge")
        .unwrap_or_else(|| panic!("a checked index emits a compare — IR:\n{ir}"));
    let gep = ir
        .find("getelementptr inbounds [4 x i32]")
        .unwrap_or_else(|| panic!("the access emits its typed GEP — IR:\n{ir}"));
    assert!(
        guard < gep,
        "the bounds compare must precede the inbounds GEP — IR:\n{ir}",
    );
}

/// Compiles `fn f(n : i32[]) : i64 { return n.length; }` with the stamped length
/// source of the `ArrayLen` node under test.
fn array_len_ir(len_source: HirLenSource) -> String {
    use axle_hir::expr::HirArrayLen;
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
    let len = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I64,
        HirExprKind::ArrayLen(HirArrayLen {
            receiver: Box::new(recv),
            len_source,
        }),
    );
    let f = HirFunction {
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
    };
    let mut hir = HirProgram::new();
    hir.push_function(f);
    let ctx = Context::new();
    let module = compile_hir_to_module(&hir, &ctx, "t").unwrap();
    module.verify().unwrap();
    module.ir_text()
}

/// `arr.length` under a constant stamp is the constant itself: no header word is
/// read, so the value cannot disagree with the count sema stamped.
#[test]
fn test_array_len_const_source_returns_the_stamped_count_without_a_load() {
    let ir = array_len_ir(HirLenSource::Const(4));
    assert!(
        ir.contains("ret i64 4"),
        "a constant length source must return the stamped count — IR:\n{ir}",
    );
    assert!(
        !ir.contains(crate::labels::LL_IDX_LEN_GEP),
        "a constant length source must not address the header — IR:\n{ir}",
    );
}

/// `arr.length` under a header stamp reads the length word after the capacity.
#[test]
fn test_array_len_header_source_reads_the_header_length_word() {
    let ir = array_len_ir(HirLenSource::Header);
    assert!(
        ir.lines()
            .any(|l| l.contains(crate::labels::LL_IDX_LEN_GEP) && l.contains("getelementptr")),
        "a header length source must address the length word — IR:\n{ir}",
    );
    assert!(
        !ir.contains("ret i64 4"),
        "a header length source must not fold to a constant — IR:\n{ir}",
    );
}

/// The header length is a count, so its load carries the `[0, i64::MAX)` range that
/// lets the guard's unsigned compare and a loop's signed compare read one value.
#[test]
fn test_array_len_header_load_carries_nonnegative_range() {
    let ir = array_len_ir(HirLenSource::Header);
    assert!(
        ir.lines().any(|l| l.contains("= load i64")
            && l.contains(crate::labels::LL_IDX_LEN_LOAD)
            && l.contains("!range")),
        "the header length load must carry a !range attachment — IR:\n{ir}",
    );
}

/// Error case: indexing a receiver that peels to no element type (a bare `i32`)
/// surfaces the `index_receiver_not_indexable` internal error instead of
/// panicking. It is neither a `Local` nor a `Param`, so it reaches the generic
/// arm of `receiver_base_ptr`.
#[test]
fn index_non_indexable_receiver_is_internal_error() {
    use axle_hir_core::stamp::Stamped;

    use axle_hir::expr::HirIndexExpr;
    let ix = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::Index(HirIndexExpr {
            // A bare `i32` value is not a pointer / array.
            receiver: Box::new(int(99)),
            idx: Box::new(int(0)),
            idx_signedness: IndexSignedness::default(),
            check: Stamped::synthesised_in_bounds(),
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

/// A struct literal's field is the third place a value crosses into a declared
/// slot, after an annotated `let` and an assignment. It reconciles the width
/// against the **declaration** and nothing else.
mod struct_init_field_slot {
    use super::*;

    /// `struct Wide { big : <field_ty> }`: one field, so the IR has one store.
    fn wide_with(hir: &mut HirProgram, field_ty: HirType) -> axle_hir_core::ids::TypeId {
        hir.add_type(HirTypeDef::Struct {
            name: "Wide".into(),
            fields: vec![HirField {
                name: "big".into(),
                ty: field_ty,
                span: Span::dummy(),
                visibility: Visibility::Public,
            }],
            traits: vec![],
            methods: vec![],
            span: Span::dummy(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
        })
    }

    /// An `i32` parameter, the initialiser shape the front end produces for the
    /// narrower side; sema gives a literal the slot's type outright
    /// (`coerce::into_slot`), so a literal would never reach the coercion.
    fn i32_param() -> axle_hir::program::HirParameter {
        axle_hir::program::HirParameter {
            id: ParamId::new(0),
            name: "n".into(),
            ty: HirType::I32,
            ownership: OwnershipKind::Borrowed,
            span: Span::dummy(),
            slot_class: SlotClass::default(),
            abi_attrs: ParamAbiAttrs::default(),
            container_move: Default::default(),
            rc_convention: Default::default(),
            body_keep: Default::default(),
            nullability: Default::default(),
            passing: Default::default(),
            ..Default::default()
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

    /// `init` as sema hands it over when it is narrower than the slot: wrapped
    /// in the widening cast `lower_into_slot` puts on it.
    fn widened_to_i64(init: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I64,
            HirExprKind::Cast(axle_hir::expr::HirCastExpr {
                signedness: Default::default(),
                expr: Box::new(init),
                to: HirType::I64,
                kind: axle_hir_core::ops::CastKind::IntWidening,
                narrowing_fit: Default::default(),
            }),
        )
    }

    /// Push `fn f(n : i32) { Wide { big: <init> }; }` onto `hir`.
    fn push_literal_function(
        hir: &mut HirProgram,
        ty: axle_hir_core::ids::TypeId,
        init: HirExpr,
        takes_n: bool,
    ) {
        let lit = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::User(ty),
            HirExprKind::StructInit(axle_hir::expr::HirStructInit {
                ty,
                fields: vec![HirFieldInit {
                    index: FieldIndex::new(0),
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
    }

    /// `fn f(n : i32) { Wide { big: <init> }; }` as IR text. Assembling at all is
    /// half of every assertion: the kernel's checked store refuses a value whose
    /// shape is not the field's.
    fn module_ir(
        hir: &mut HirProgram,
        ty: axle_hir_core::ids::TypeId,
        init: HirExpr,
        takes_n: bool,
    ) -> String {
        push_literal_function(hir, ty, init, takes_n);
        let ctx = Context::new();
        let module = compile_hir_to_module(hir, &ctx, "t")
            .expect("a struct literal whose field crossing is reconciled assembles");
        module
            .verify()
            .expect("the reconciled store agrees with the slot LLVM was given");
        module.ir_text()
    }

    /// The emitter widens nothing on its own: a narrower value that reaches the
    /// field without its cast is refused by the checked store, where converting
    /// it here would hide a cast sema forgot.
    #[test]
    fn test_struct_init_narrower_field_value_without_its_cast_is_refused() {
        let mut hir = HirProgram::new();
        let ty = wide_with(&mut hir, HirType::I64);
        push_literal_function(&mut hir, ty, param_ref(), true);
        let ctx = Context::new();
        assert!(compile_hir_to_module(&hir, &ctx, "t").is_err());
    }

    /// Assignability widens, so an `i32` expression is accepted for an `i64`
    /// field, and sema hands it over inside the widening cast; the `sext` shows
    /// the cast was transcribed.
    #[test]
    fn test_struct_init_field_value_widened_by_sema_is_stored_at_the_slot_width() {
        let mut hir = HirProgram::new();
        let ty = wide_with(&mut hir, HirType::I64);
        let ir = module_ir(&mut hir, ty, widened_to_i64(param_ref()), true);
        assert!(
            ir.contains("sext"),
            "an i32 initialiser must be widened to the i64 slot — IR was:\n{ir}",
        );
    }

    /// The control: a field already at the initialiser's width is stored
    /// untouched, so a check that cannot tell the cases apart fails here.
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

    /// An enum-typed field takes the value as it comes, since a variant
    /// reference already carries the enum's layout. The assertion is on the
    /// *stored operand type*: an `insertvalue` would fold to the same constant,
    /// so counting instructions could not tell the cases apart.
    #[test]
    fn test_struct_init_enum_field_value_arrives_in_the_enum_layout() {
        let mut hir = HirProgram::new();
        let kind = hir.add_type(HirTypeDef::Enum {
            name: "Kind".into(),
            backing: HirType::I32,
            variants: vec![
                axle_hir::program::HirEnumVariant {
                    name: "None".into(),
                    fields: vec![],
                    discriminant: 0,
                    span: Span::dummy(),
                },
                axle_hir::program::HirEnumVariant {
                    name: "Quit".into(),
                    fields: vec![],
                    discriminant: 1,
                    span: Span::dummy(),
                },
            ],
            traits: vec![],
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
/// Written through, a pointer would land over the array's first elements while
/// later reads address the inline array: the buffer leaks and reads see
/// garbage.
#[test]
fn test_store_of_a_buffer_into_an_inline_array_slot_is_refused() {
    use axle_hir_core::ids::LocalId;

    use axle_hir::expr::{HirAssignExpr, HirLValue, HirNewArray};
    use axle_hir::program::HirLocal;
    use axle_hir::stmt::HirVariableDecl;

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
        HirExprKind::NewArray(HirNewArray {
            elem: HirType::I32,
            count: Box::new(int(4)),
            strategy: HirAllocStrategy::LibcUnzeroed,
            count_proof: Box::new(ArrayCountProof {
                check: ArrayCountCheck::None,
                ..Default::default()
            }),
            data_init: DataInit::Unzeroed,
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
