//! Integration tests for the assignment family — `=`,
//! compound (`+=`), increment / decrement, deref. Each test
//! drives `compile_hir_to_module` on a minimal `HirProgram`
//! and inspects the produced IR.

use axle_common::Mutability;
use axle_diagnostics::Span;
use axle_hir_core::ids::{HirNodeId, LocalId, ParamId};
use axle_hir_core::naming::Visibility;
use axle_hir_core::ops::{ArithOp, BitOp, CompoundOp, IncDecOp};
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::stamp::{PassId, Reason, Stamped};
use axle_hir_core::ty::{ArraySize, HirType};
use axle_hir_core::verdict::{
    AccessBytes, ArithFit, ArithOverflow, HirLenSource, IndexSignedness, OverflowSafety,
    ParamAbiAttrs, SlotClass,
};

use axle_hir::expr::{
    HirCompoundExpr, HirExpr, HirExprKind, HirFieldExpr, HirFieldInit, HirIncDecExpr, HirLValue,
};
use axle_hir::program::{HirField, HirFunction, HirLocal, HirParameter, HirProgram, HirTypeDef};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

use axle_codegen_llvm_kernel::ir::Context;

use crate::compile_hir_to_module;
use crate::ops::overflow::assert_unproven_plain;

fn int(v: i128) -> HirExpr {
    HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::IntLiteral(v),
    )
}

#[test]
fn assign_to_local_compiles() {
    // fn f() : i32 { let x : i32 = 0; x = 7; return x; }
    let local = LocalId::new(0);
    let stmts = vec![
        HirStmt::new(
            HirStmtKind::VariableDecl(axle_hir::stmt::HirVariableDecl {
                local,
                name: "x".into(),
                ty: HirType::I32,
                init: Some(int(0)),
                mutability: Mutability::Mutable,
            }),
            Span::dummy(),
        ),
        HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                HirType::I32,
                HirExprKind::Assign(axle_hir::expr::HirAssignExpr {
                    target: HirLValue::Local(local),
                    value: Box::new(int(7)),
                }),
            )),
            Span::dummy(),
        ),
        HirStmt::new(
            HirStmtKind::Return(Some(HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                HirType::I32,
                HirExprKind::Local(local),
            ))),
            Span::dummy(),
        ),
    ];
    let f = HirFunction {
        name: "f".into(),
        return_type: HirType::I32,
        body: HirBlock::new(stmts, Span::dummy()),
        span: Span::dummy(),
        ..Default::default()
    };
    let mut hir = HirProgram::new();
    hir.push_function(f);
    let ctx = Context::new();
    let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
    m.verify().unwrap();
}

#[test]
fn compound_add_assign_compiles() {
    // fn f() : i32 { let x : i32 = 1; x += 2; return x; }
    let local = LocalId::new(0);
    let stmts = vec![
        HirStmt::new(
            HirStmtKind::VariableDecl(axle_hir::stmt::HirVariableDecl {
                local,
                name: "x".into(),
                ty: HirType::I32,
                init: Some(int(1)),
                mutability: Mutability::Mutable,
            }),
            Span::dummy(),
        ),
        HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                HirType::I32,
                HirExprKind::Compound(axle_hir::expr::HirCompoundExpr {
                    exactness: Default::default(),
                    op: CompoundOp::Arith(ArithOp::Add),
                    target: HirLValue::Local(local),
                    value: Box::new(int(2)),
                }),
            )),
            Span::dummy(),
        ),
        HirStmt::new(
            HirStmtKind::Return(Some(HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                HirType::I32,
                HirExprKind::Local(local),
            ))),
            Span::dummy(),
        ),
    ];
    let f = HirFunction {
        name: "f".into(),
        return_type: HirType::I32,
        body: HirBlock::new(stmts, Span::dummy()),
        span: Span::dummy(),
        ..Default::default()
    };
    let mut hir = HirProgram::new();
    hir.push_function(f);
    let ctx = Context::new();
    let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
    m.verify().unwrap();
    let ir = m.ir_text();
    // The compound read must consume the slot's pending
    // store rather than let the DSE erase it. The init `store i32 1`
    // must survive, or `x += 2` reads uninitialised memory. A
    // verify()-only assertion misses this — the IR stays well-formed.
    assert!(
        ir.contains("store i32 1"),
        "init store must survive a compound read — IR was:\n{}",
        ir
    );
}

#[test]
fn compound_bit_or_assign_compiles() {
    // fn f() : i32 { let x : i32 = 12; x |= 3; return x; }
    //
    // Exercises the `CompoundOp::Bit` path through `apply_bit_op` —
    // the only codegen coverage of the compound-bit lowering. Both
    // operands are integers (sema's bitwise gate guarantees this), so
    // `expect_int` extracts them without surfacing the internal error,
    // and `m.verify()` confirms the emitted `or i32` IR is well-formed.
    let local = LocalId::new(0);
    let stmts = vec![
        HirStmt::new(
            HirStmtKind::VariableDecl(axle_hir::stmt::HirVariableDecl {
                local,
                name: "x".into(),
                ty: HirType::I32,
                init: Some(int(12)),
                mutability: Mutability::Mutable,
            }),
            Span::dummy(),
        ),
        HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                HirType::I32,
                HirExprKind::Compound(axle_hir::expr::HirCompoundExpr {
                    exactness: Default::default(),
                    op: CompoundOp::Bit(BitOp::Or),
                    target: HirLValue::Local(local),
                    value: Box::new(int(3)),
                }),
            )),
            Span::dummy(),
        ),
        HirStmt::new(
            HirStmtKind::Return(Some(HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                HirType::I32,
                HirExprKind::Local(local),
            ))),
            Span::dummy(),
        ),
    ];
    let f = HirFunction {
        name: "f".into(),
        return_type: HirType::I32,
        body: HirBlock::new(stmts, Span::dummy()),
        span: Span::dummy(),
        ..Default::default()
    };
    let mut hir = HirProgram::new();
    hir.push_function(f);
    let ctx = Context::new();
    let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
    m.verify().unwrap();
    let ir = m.ir_text();
    assert!(
        ir.contains("or i32"),
        "compound `|=` must lower to an `or i32` — IR was:\n{}",
        ir
    );
}

/// `v >>= w` on unsigned lanes must lower to the same `lshr` the stand-alone
/// `v >> w` does. The compound path has no node of its own to carry a stamp and
/// reads the slot type's signedness, which for a vector is its lane's — an
/// answer of the inert default there would be an `ashr`.
#[test]
fn test_compound_shift_right_on_unsigned_lane_vector_emits_lshr() {
    let vec_ty = HirType::Vec {
        elem: Box::new(HirType::U32),
        lanes: 8,
    };
    let param = |i: u32| {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            vec_ty.clone(),
            HirExprKind::Param(ParamId::new(i)),
        )
    };
    let local = LocalId::new(0);
    let stmts = vec![
        HirStmt::new(
            HirStmtKind::VariableDecl(axle_hir::stmt::HirVariableDecl {
                local,
                name: "v".into(),
                ty: vec_ty.clone(),
                init: Some(param(0)),
                mutability: Mutability::Mutable,
            }),
            Span::dummy(),
        ),
        HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                vec_ty.clone(),
                HirExprKind::Compound(axle_hir::expr::HirCompoundExpr {
                    exactness: Default::default(),
                    op: CompoundOp::Bit(BitOp::Shr),
                    target: HirLValue::Local(local),
                    value: Box::new(param(1)),
                }),
            )),
            Span::dummy(),
        ),
        HirStmt::new(
            HirStmtKind::Return(Some(HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                vec_ty.clone(),
                HirExprKind::Local(local),
            ))),
            Span::dummy(),
        ),
    ];
    let params = (0..2)
        .map(|i| HirParameter {
            id: ParamId::new(i),
            name: format!("p{i}"),
            ty: vec_ty.clone(),
            ..Default::default()
        })
        .collect();
    let f = HirFunction {
        name: "f".into(),
        params,
        return_type: vec_ty.clone(),
        body: HirBlock::new(stmts, Span::dummy()),
        span: Span::dummy(),
        ..Default::default()
    };
    let mut hir = HirProgram::new();
    hir.push_function(f);
    let ctx = Context::new();
    let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
    m.verify().unwrap();
    let ir = m.ir_text();
    assert!(ir.contains("lshr <8 x i32>"), "IR was:\n{ir}");
    assert!(
        !ir.contains("ashr"),
        "an unsigned lane has no sign to keep; IR was:\n{ir}"
    );
}

#[test]
fn assign_to_field_of_heap_pointer_compiles() {
    // struct Point { x: i32 }; fn f(p : &Point) : void {
    //   p.x = 42;
    // }
    use axle_common::OwnershipKind;
    use axle_hir_core::ids::{ParamId, TypeId};

    use axle_hir::program::{HirField, HirParameter, HirTypeDef};

    let point_id = TypeId::new(0);
    let p_param = ParamId::new(0);
    let body = vec![HirStmt::new(
        HirStmtKind::Expression(HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Assign(axle_hir::expr::HirAssignExpr {
                target: HirLValue::Field {
                    receiver: Box::new(HirExpr::new(
                        HirNodeId::new(0),
                        Span::dummy(),
                        HirType::HeapOwned(Box::new(HirType::User(point_id))),
                        HirExprKind::Param(p_param),
                    )),
                    index: FieldIndex::new(0),
                    origin: point_id,
                    bytes: AccessBytes::default(),
                },
                value: Box::new(int(42)),
            }),
        )),
        Span::dummy(),
    )];
    let f = HirFunction {
        name: "f".into(),
        params: vec![HirParameter {
            id: p_param,
            name: "p".into(),
            ty: HirType::HeapOwned(Box::new(HirType::User(point_id))),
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
        }],
        return_type: HirType::Unit,
        body: HirBlock::new(body, Span::dummy()),
        span: Span::dummy(),
        ..Default::default()
    };
    let mut hir = HirProgram::new();
    hir.push_type(HirTypeDef::Struct {
        name: "Point".into(),
        fields: vec![HirField {
            name: "x".into(),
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
    hir.push_function(f);
    let ctx = Context::new();
    let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
    m.verify().unwrap();
}

/// `let p = Point{x:1,y:2}; p.x = 42; return p.x;` — a field write
/// through a **by-value struct local** must mutate `p`'s own slot, not
/// a discarded spill. The receiver must resolve to `p`'s own backing
/// slot (value-type field semantics); were it lowered to a value and
/// spilled into `lv.recv.tmp`, the store would hit a throwaway alloca
/// and the write would be silently lost. Guard: the write-path spill
/// temp must be absent. Runtime observability of the stored `42` is covered
/// end-to-end by `tests/samples/compile_pass/structs/struct_field_write.axle`.
#[test]
fn field_write_through_value_struct_local_persists() {
    use axle_hir::expr::HirFieldInit;
    use axle_hir::program::{HirField, HirTypeDef};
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
    let p = LocalId::new(0);
    let local_p = || {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::User(point_id),
            HirExprKind::Local(p),
        )
    };
    let stmts = vec![
        HirStmt::new(
            HirStmtKind::VariableDecl(axle_hir::stmt::HirVariableDecl {
                local: p,
                name: "p".into(),
                ty: HirType::User(point_id),
                init: Some(HirExpr::new(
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
                )),
                mutability: Mutability::Mutable,
            }),
            Span::dummy(),
        ),
        HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                HirType::I32,
                HirExprKind::Assign(axle_hir::expr::HirAssignExpr {
                    target: HirLValue::Field {
                        receiver: Box::new(local_p()),
                        index: FieldIndex::new(0),
                        origin: point_id,
                        bytes: AccessBytes::default(),
                    },
                    value: Box::new(int(42)),
                }),
            )),
            Span::dummy(),
        ),
        HirStmt::new(
            HirStmtKind::Return(Some(HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                HirType::I32,
                HirExprKind::Field(axle_hir::expr::HirFieldExpr {
                    receiver: Box::new(local_p()),
                    index: FieldIndex::new(0),
                    origin: point_id,
                    load_attrs: Default::default(),
                    bytes: AccessBytes::default(),
                    receiver_storage: Default::default(),
                }),
            ))),
            Span::dummy(),
        ),
    ];
    let f = HirFunction {
        name: "f".into(),
        return_type: HirType::I32,
        body: HirBlock::new(stmts, Span::dummy()),
        span: Span::dummy(),
        ..Default::default()
    };
    hir.push_function(f);
    let ctx = Context::new();
    let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
    m.verify().unwrap();
    let ir = m.ir_text();
    assert!(
        !ir.contains("lv.recv.tmp"),
        "field write through a value-struct local must target the local's own \
         slot, not a discarded spill — IR was:\n{}",
        ir,
    );
}

#[test]
fn post_inc_compiles() {
    // fn f() : i32 { let x : i32 = 0; x++; return x; }
    let local = LocalId::new(0);
    let stmts = vec![
        HirStmt::new(
            HirStmtKind::VariableDecl(axle_hir::stmt::HirVariableDecl {
                local,
                name: "x".into(),
                ty: HirType::I32,
                init: Some(int(0)),
                mutability: Mutability::Mutable,
            }),
            Span::dummy(),
        ),
        HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                HirType::I32,
                HirExprKind::IncDec(axle_hir::expr::HirIncDecExpr {
                    exactness: Default::default(),
                    target: HirLValue::Local(local),
                    op: IncDecOp::PostInc,
                }),
            )),
            Span::dummy(),
        ),
        HirStmt::new(
            HirStmtKind::Return(Some(HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                HirType::I32,
                HirExprKind::Local(local),
            ))),
            Span::dummy(),
        ),
    ];
    let f = HirFunction {
        name: "f".into(),
        return_type: HirType::I32,
        body: HirBlock::new(stmts, Span::dummy()),
        span: Span::dummy(),
        ..Default::default()
    };
    let mut hir = HirProgram::new();
    hir.push_function(f);
    let ctx = Context::new();
    let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
    m.verify().unwrap();
    let ir = m.ir_text();
    // `x++` must consume the slot's pending store. The
    // init `store i32 0` must survive, or the increment reads
    // uninitialised memory.
    assert!(
        ir.contains("store i32 0"),
        "init store must survive a post-increment read — IR was:\n{}",
        ir
    );
}

/// `x = 7; let y = x;` in straight-line code must reuse the
/// stored SSA value for `y` instead of emitting `store … x` +
/// `load x`. Regression guard for the store-forwarding cache —
/// at -O2+ mem2reg + GVN already produce this shape, but at -O0
/// the unoptimised IR was paying the round-trip on every
/// assignment-then-read pair.
#[test]
fn store_forward_skips_reload_in_same_block() {
    // fn f() : i32 { let x : i32 = 0; x = 7; return x; }
    let local = LocalId::new(0);
    let stmts = vec![
        HirStmt::new(
            HirStmtKind::VariableDecl(axle_hir::stmt::HirVariableDecl {
                local,
                name: "x".into(),
                ty: HirType::I32,
                init: Some(int(0)),
                mutability: Mutability::Mutable,
            }),
            Span::dummy(),
        ),
        HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                HirType::I32,
                HirExprKind::Assign(axle_hir::expr::HirAssignExpr {
                    target: HirLValue::Local(local),
                    value: Box::new(int(7)),
                }),
            )),
            Span::dummy(),
        ),
        HirStmt::new(
            HirStmtKind::Return(Some(HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                HirType::I32,
                HirExprKind::Local(local),
            ))),
            Span::dummy(),
        ),
    ];
    let f = HirFunction {
        name: "f".into(),
        return_type: HirType::I32,
        body: HirBlock::new(stmts, Span::dummy()),
        span: Span::dummy(),
        ..Default::default()
    };
    let mut hir = HirProgram::new();
    hir.push_function(f);
    let ctx = Context::new();
    let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
    m.verify().unwrap();
    let ir = m.ir_text();
    // The init store still happens. After `x = 7`, the return
    // path should reuse the stored 7 directly — `ret i32 7` —
    // instead of going through a `load i32, ptr %x`.
    assert!(
        ir.contains("ret i32 7"),
        "store-forwarding should let the return reuse the stored SSA — IR was:\n{}",
        ir,
    );
}

/// `let x = 42; return x;` in a single block must skip the alloca
/// reload. Counterpart to `store_forward_skips_reload_in_same_block`
/// for the **variable-decl** path: the assign-side cache prime was
/// always wired, but the let-side store wasn't priming the cache —
/// idioms like `let v = state % N; if (v < 0) { … }` paid a
/// redundant `load i32, ptr %v` even though the init's SSA value
/// was in hand. Mutability is `Mutable` so sema's `slot_class` keeps
/// the local on the alloca path (the `Direct` short-circuit only
/// fires for never-mutated locals).
#[test]
fn store_forward_primes_cache_after_variable_decl() {
    let local = LocalId::new(0);
    let stmts = vec![
        HirStmt::new(
            HirStmtKind::VariableDecl(axle_hir::stmt::HirVariableDecl {
                local,
                name: "x".into(),
                ty: HirType::I32,
                init: Some(int(42)),
                mutability: Mutability::Mutable,
            }),
            Span::dummy(),
        ),
        HirStmt::new(
            HirStmtKind::Return(Some(HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                HirType::I32,
                HirExprKind::Local(local),
            ))),
            Span::dummy(),
        ),
    ];
    let f = HirFunction {
        name: "f".into(),
        return_type: HirType::I32,
        body: HirBlock::new(stmts, Span::dummy()),
        span: Span::dummy(),
        ..Default::default()
    };
    let mut hir = HirProgram::new();
    hir.push_function(f);
    let ctx = Context::new();
    let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
    m.verify().unwrap();
    let ir = m.ir_text();
    // The init still stores 42 to the alloca. The return must reuse
    // the SSA constant directly — no `load i32, ptr %x` between
    // `store i32 42` and `ret`.
    assert!(
        ir.contains("ret i32 42"),
        "variable-decl store-forwarding should let the return reuse the init SSA — IR was:\n{}",
        ir,
    );
    assert!(
        !ir.contains("load i32, ptr %x"),
        "no reload from the alloca should be emitted — IR was:\n{}",
        ir,
    );
}

/// Consecutive `x = …; x = …;` without an intercalated read of `x`
/// must leave exactly one `store i32 …, ptr %x` in the IR — the
/// prior stores have no observable consumer and are erased by the
/// dead-store tracker.
#[test]
fn consecutive_stores_to_same_local_collapse_to_one() {
    // fn f() : i32 { let x : i32 = 1; x = 2; x = 3; return x; }
    let local = LocalId::new(0);
    let assign = |v: i128| {
        HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                HirType::I32,
                HirExprKind::Assign(axle_hir::expr::HirAssignExpr {
                    target: HirLValue::Local(local),
                    value: Box::new(int(v)),
                }),
            )),
            Span::dummy(),
        )
    };
    let stmts = vec![
        HirStmt::new(
            HirStmtKind::VariableDecl(axle_hir::stmt::HirVariableDecl {
                local,
                name: "x".into(),
                ty: HirType::I32,
                init: Some(int(1)),
                mutability: Mutability::Mutable,
            }),
            Span::dummy(),
        ),
        assign(2),
        assign(3),
        HirStmt::new(
            HirStmtKind::Return(Some(HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                HirType::I32,
                HirExprKind::Local(local),
            ))),
            Span::dummy(),
        ),
    ];
    let f = HirFunction {
        name: "f".into(),
        return_type: HirType::I32,
        body: HirBlock::new(stmts, Span::dummy()),
        span: Span::dummy(),
        ..Default::default()
    };
    let mut hir = HirProgram::new();
    hir.push_function(f);
    let ctx = Context::new();
    let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
    m.verify().unwrap();
    let ir = m.ir_text();
    let store_count = ir.matches("store i32").count();
    assert_eq!(
        store_count, 1,
        "expected DSE to collapse the three stores into one — IR was:\n{}",
        ir,
    );
    // The surviving store must carry the last value (`3`), and the
    // return must reuse the SSA constant via store-forward.
    assert!(
        ir.contains("ret i32 3"),
        "return should reuse the last assigned SSA constant — IR was:\n{}",
        ir,
    );
}

/// Helper: a `bool[N]` parameter and a `LocalId` for indexing it.
#[cfg(test)]
fn bool_array_param() -> (axle_hir::program::HirParameter, HirType) {
    use axle_hir_core::ids::ParamId;
    use axle_hir_core::ty::ArraySize;

    use axle_hir::program::HirParameter;
    let arr_ty = HirType::Array {
        elem: Box::new(HirType::Bool),
        size: ArraySize::Static(4),
    };
    (
        HirParameter {
            id: ParamId::new(0),
            name: "arr".into(),
            ty: arr_ty.clone(),
            ..Default::default()
        },
        arr_ty,
    )
}

/// Writing a `Bool` into a `bool[N]` element must widen the `i1` value
/// to its `i8` storage shape before the store (`store i8`) — the slot is
/// byte-wide. The `assign` path's `widen_to_storage` is the load-bearing
/// step; a regression would store an `i1` into an `i8` slot (IR the
/// verifier rejects) or under-write the storage byte.
#[test]
fn assign_bool_to_array_element_widens_to_i8() {
    let (param, arr_ty) = bool_array_param();
    let recv = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        arr_ty,
        HirExprKind::Param(ParamId::new(0)),
    );
    let target = HirLValue::Index {
        receiver: Box::new(recv),
        idx: Box::new(int(0)),
        idx_signedness: IndexSignedness::default(),
        check: Stamped::synthesised_in_bounds(),
        len_source: HirLenSource::Unknown,
        bytes: AccessBytes::default(),
    };
    let body = vec![HirStmt::new(
        HirStmtKind::Expression(HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Bool,
            HirExprKind::Assign(axle_hir::expr::HirAssignExpr {
                target,
                value: Box::new(HirExpr::new(
                    HirNodeId::new(0),
                    Span::dummy(),
                    HirType::Bool,
                    HirExprKind::BoolLiteral(true),
                )),
            }),
        )),
        Span::dummy(),
    )];
    let f = HirFunction {
        name: "f".into(),
        params: vec![param],
        return_type: HirType::Unit,
        body: HirBlock::new(body, Span::dummy()),
        span: Span::dummy(),
        ..Default::default()
    };
    let mut hir = HirProgram::new();
    hir.push_function(f);
    let ctx = Context::new();
    let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
    m.verify().unwrap();
    let ir = m.ir_text();
    assert!(
        ir.contains("store i8"),
        "writing bool into a bool[N] element must store i8 — IR was:\n{}",
        ir,
    );
}

/// `arr[i] += v` on an `i32[]` element must lower the read-modify-write
/// through the same `compute_index_gep` for both the load and the store
/// (read↔write lock-step) and produce verifiable IR with an `add i32`.
#[test]
fn compound_add_assign_to_array_element_compiles() {
    let arr_ty = HirType::Array {
        elem: Box::new(HirType::I32),
        size: ArraySize::Static(4),
    };
    let recv = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        arr_ty.clone(),
        HirExprKind::Param(ParamId::new(0)),
    );
    let target = HirLValue::Index {
        receiver: Box::new(recv),
        idx: Box::new(int(1)),
        idx_signedness: IndexSignedness::default(),
        check: Stamped::synthesised_in_bounds(),
        len_source: HirLenSource::Unknown,
        bytes: AccessBytes::default(),
    };
    let body = vec![HirStmt::new(
        HirStmtKind::Expression(HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Compound(axle_hir::expr::HirCompoundExpr {
                exactness: Default::default(),
                op: CompoundOp::Arith(ArithOp::Add),
                target,
                value: Box::new(int(5)),
            }),
        )),
        Span::dummy(),
    )];
    let f = HirFunction {
        name: "f".into(),
        params: vec![HirParameter {
            id: ParamId::new(0),
            name: "arr".into(),
            ty: arr_ty,
            ..Default::default()
        }],
        return_type: HirType::Unit,
        body: HirBlock::new(body, Span::dummy()),
        span: Span::dummy(),
        ..Default::default()
    };
    let mut hir = HirProgram::new();
    hir.push_function(f);
    let ctx = Context::new();
    let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
    m.verify().unwrap();
    let ir = m.ir_text();
    assert_unproven_plain(&ir, "llvm.sadd.with.overflow.i32", "add i32");
}

/// `arr[i]++` on an `i32[]` element must verify — inc/dec on an indexed
/// target routes its load/store through `typed_load`/`typed_store`,
/// carrying the same TBAA the compound path does.
#[test]
fn post_inc_array_element_compiles() {
    let arr_ty = HirType::Array {
        elem: Box::new(HirType::I32),
        size: ArraySize::Static(4),
    };
    let recv = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        arr_ty.clone(),
        HirExprKind::Param(ParamId::new(0)),
    );
    let target = HirLValue::Index {
        receiver: Box::new(recv),
        idx: Box::new(int(2)),
        idx_signedness: IndexSignedness::default(),
        check: Stamped::synthesised_in_bounds(),
        len_source: HirLenSource::Unknown,
        bytes: AccessBytes::default(),
    };
    let body = vec![HirStmt::new(
        HirStmtKind::Expression(HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IncDec(axle_hir::expr::HirIncDecExpr {
                exactness: Default::default(),
                target,
                op: IncDecOp::PostInc,
            }),
        )),
        Span::dummy(),
    )];
    let f = HirFunction {
        name: "f".into(),
        params: vec![HirParameter {
            id: ParamId::new(0),
            name: "arr".into(),
            ty: arr_ty,
            ..Default::default()
        }],
        return_type: HirType::Unit,
        body: HirBlock::new(body, Span::dummy()),
        span: Span::dummy(),
        ..Default::default()
    };
    let mut hir = HirProgram::new();
    hir.push_function(f);
    let ctx = Context::new();
    let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
    m.verify().unwrap();
    let ir = m.ir_text();
    assert_unproven_plain(&ir, "llvm.sadd.with.overflow.i32", "add i32");
}

/// `&local` over a mutable local must return the local's own alloca
/// address (a stable identity), exercising the `addr_of` `Local` arm.
#[test]
fn addr_of_local_returns_alloca() {
    let local = LocalId::new(0);
    let stmts = vec![
        HirStmt::new(
            HirStmtKind::VariableDecl(axle_hir::stmt::HirVariableDecl {
                local,
                name: "x".into(),
                ty: HirType::I32,
                init: Some(int(7)),
                mutability: Mutability::Mutable,
            }),
            Span::dummy(),
        ),
        HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                HirType::Ptr(Some(Box::new(HirType::I32))),
                HirExprKind::AddrOf(Box::new(HirExpr::new(
                    HirNodeId::new(0),
                    Span::dummy(),
                    HirType::I32,
                    HirExprKind::Local(local),
                ))),
            )),
            Span::dummy(),
        ),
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
    let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
    m.verify().unwrap();
}

/// `&<literal>` (a non-lvalue operand) hits the `addr_of` fallback: it
/// evaluates into a fresh entry alloca and returns its address. Locks the
/// fallback's semantics (a throwaway temp) so changing them is a conscious
/// decision, and proves the emitted IR verifies.
#[test]
fn addr_of_literal_uses_fallback_temp() {
    let body = vec![HirStmt::new(
        HirStmtKind::Expression(HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Ptr(Some(Box::new(HirType::I32))),
            HirExprKind::AddrOf(Box::new(int(99))),
        )),
        Span::dummy(),
    )];
    let f = HirFunction {
        name: "f".into(),
        return_type: HirType::Unit,
        body: HirBlock::new(body, Span::dummy()),
        span: Span::dummy(),
        ..Default::default()
    };
    let mut hir = HirProgram::new();
    hir.push_function(f);
    let ctx = Context::new();
    let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
    m.verify().unwrap();
    let ir = m.ir_text();
    assert!(
        ir.contains("alloca"),
        "the addr_of fallback must spill the literal into a temp alloca — IR was:\n{}",
        ir,
    );
}

/// `*p = …`-style deref read of a pointer param compiles: the operand is
/// a pointer, so `deref` loads through it. Guards the happy path of the
/// `deref` lowering.
#[test]
fn deref_pointer_param_loads() {
    use axle_hir_core::ids::ParamId;

    use axle_hir::program::HirParameter;
    let ptr_ty = HirType::Ptr(Some(Box::new(HirType::I32)));
    let deref = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::Deref(Box::new(HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            ptr_ty.clone(),
            HirExprKind::Param(ParamId::new(0)),
        ))),
    );
    let f = HirFunction {
        name: "f".into(),
        params: vec![HirParameter {
            id: ParamId::new(0),
            name: "p".into(),
            ty: ptr_ty,
            ..Default::default()
        }],
        return_type: HirType::I32,
        body: HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Return(Some(deref)),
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
    let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
    m.verify().unwrap();
    let ir = m.ir_text();
    assert!(
        ir.contains("load i32"),
        "deref of a pointer param must load i32 — IR was:\n{}",
        ir,
    );
}

/// Error case: an `Assign` whose target is `HirLValue::Error`
/// must surface a typed internal error (lvalue resolution fails loudly),
/// never panic.
#[test]
fn assign_to_lvalue_error_is_internal_error() {
    let body = vec![HirStmt::new(
        HirStmtKind::Expression(HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Assign(axle_hir::expr::HirAssignExpr {
                target: HirLValue::Error,
                value: Box::new(int(1)),
            }),
        )),
        Span::dummy(),
    )];
    let f = HirFunction {
        name: "f".into(),
        return_type: HirType::Unit,
        body: HirBlock::new(body, Span::dummy()),
        span: Span::dummy(),
        ..Default::default()
    };
    let mut hir = HirProgram::new();
    hir.push_function(f);
    let ctx = Context::new();
    assert!(
        compile_hir_to_module(&hir, &ctx, "t").is_err(),
        "an Assign to HirLValue::Error must surface an internal error, not panic",
    );
}

/// An inline `i32[4]` type, the shape whose extent lives in the binding's own
/// slot rather than behind a buffer pointer.
fn inline_array_4() -> HirType {
    HirType::Array {
        elem: Box::new(HirType::I32),
        size: ArraySize::Static(4),
    }
}

/// `id` read as a binding of `ty`.
fn local_ref(id: LocalId, ty: &HirType) -> HirExpr {
    HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        ty.clone(),
        HirExprKind::Local(id),
    )
}

/// `receiver[index]` as a write target.
fn index_lvalue(receiver: HirExpr, index: i128) -> HirLValue {
    HirLValue::Index {
        receiver: Box::new(receiver),
        idx: Box::new(int(index)),
        idx_signedness: IndexSignedness::default(),
        check: Stamped::synthesised_in_bounds(),
        len_source: HirLenSource::Const(4),
        bytes: AccessBytes::default(),
    }
}

/// `a[0] = 9` writes inside the slot of the inline `i32[4]` local `a`, so the
/// whole-slot value the declaration cached no longer describes it. The copy
/// `let c = a` must reload from the alloca; forwarding the cached aggregate
/// stores `[1, 2, 3, 4]` into `c`, and `c[0]` answers the value from before the
/// write.
#[test]
fn test_index_store_into_inline_array_invalidates_the_whole_slot_load() {
    let arr_ty = inline_array_4();
    let a = LocalId::new(0);
    let c = LocalId::new(1);
    let stmts = vec![
        HirStmt::new(
            HirStmtKind::VariableDecl(axle_hir::stmt::HirVariableDecl {
                local: a,
                name: "a".into(),
                ty: arr_ty.clone(),
                init: Some(HirExpr::new(
                    HirNodeId::new(0),
                    Span::dummy(),
                    arr_ty.clone(),
                    HirExprKind::ArrayInit(vec![int(1), int(2), int(3), int(4)]),
                )),
                mutability: Mutability::Mutable,
            }),
            Span::dummy(),
        ),
        HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                HirType::I32,
                HirExprKind::Assign(axle_hir::expr::HirAssignExpr {
                    target: index_lvalue(local_ref(a, &arr_ty), 0),
                    value: Box::new(int(9)),
                }),
            )),
            Span::dummy(),
        ),
        HirStmt::new(
            HirStmtKind::VariableDecl(axle_hir::stmt::HirVariableDecl {
                local: c,
                name: "c".into(),
                ty: arr_ty.clone(),
                init: Some(local_ref(a, &arr_ty)),
                mutability: Mutability::Mutable,
            }),
            Span::dummy(),
        ),
        HirStmt::new(
            HirStmtKind::Return(Some(HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                HirType::I32,
                HirExprKind::Index(axle_hir::expr::HirIndexExpr {
                    receiver: Box::new(local_ref(c, &arr_ty)),
                    idx: Box::new(int(0)),
                    idx_signedness: IndexSignedness::default(),
                    check: Stamped::synthesised_in_bounds(),
                    len_source: HirLenSource::Const(4),
                    bytes: AccessBytes::default(),
                }),
            ))),
            Span::dummy(),
        ),
    ];
    let f = HirFunction {
        name: "f".into(),
        return_type: HirType::I32,
        locals: vec![
            HirLocal {
                id: a,
                name: "a".into(),
                ty: arr_ty.clone(),
                slot_class: SlotClass::Alloca,
                ..Default::default()
            },
            HirLocal {
                id: c,
                name: "c".into(),
                ty: arr_ty,
                slot_class: SlotClass::Alloca,
                ..Default::default()
            },
        ],
        body: HirBlock::new(stmts, Span::dummy()),
        span: Span::dummy(),
        ..Default::default()
    };
    let mut hir = HirProgram::new();
    hir.push_function(f);
    let ctx = Context::new();
    let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
    m.verify().unwrap();
    let ir = m.ir_text();
    assert!(
        ir.contains("load [4 x i32], ptr %a"),
        "an element write into the inline array must drop the cached whole-slot \
         load, so `let c = a` reloads from the slot — IR was:\n{ir}",
    );
}

/// The field variant: `o.mem[0] = 9` writes inside the inline `i32[4]` field of
/// the by-value struct local `o`, so the whole-struct value cached for `o` is
/// stale. A later `o.mem` must reload the struct from its slot instead of
/// forwarding the bytes from before the element store.
#[test]
fn test_index_store_into_inline_array_field_invalidates_the_struct_slot_load() {
    let arr_ty = inline_array_4();
    let mut hir = HirProgram::new();
    let s = hir.add_type(HirTypeDef::Struct {
        name: "S".into(),
        fields: vec![HirField {
            name: "mem".into(),
            ty: arr_ty.clone(),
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
    let o = LocalId::new(0);
    let b = LocalId::new(1);
    let user_ty = HirType::User(s);
    let mem_expr = || {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            arr_ty.clone(),
            HirExprKind::Field(HirFieldExpr {
                receiver: Box::new(local_ref(o, &user_ty)),
                index: FieldIndex::new(0),
                origin: s,
                load_attrs: Default::default(),
                bytes: AccessBytes::default(),
                receiver_storage: Default::default(),
            }),
        )
    };
    let stmts = vec![
        HirStmt::new(
            HirStmtKind::VariableDecl(axle_hir::stmt::HirVariableDecl {
                local: o,
                name: "o".into(),
                ty: user_ty.clone(),
                init: Some(HirExpr::new(
                    HirNodeId::new(0),
                    Span::dummy(),
                    user_ty.clone(),
                    HirExprKind::StructInit(axle_hir::expr::HirStructInit {
                        ty: s,
                        fields: vec![HirFieldInit {
                            index: FieldIndex::new(0),
                            value: HirExpr::new(
                                HirNodeId::new(0),
                                Span::dummy(),
                                arr_ty.clone(),
                                HirExprKind::ArrayInit(vec![int(1), int(2), int(3), int(4)]),
                            ),
                            span: Span::dummy(),
                        }],
                        name_span: Span::dummy(),
                    }),
                )),
                mutability: Mutability::Mutable,
            }),
            Span::dummy(),
        ),
        HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                HirType::I32,
                HirExprKind::Assign(axle_hir::expr::HirAssignExpr {
                    target: index_lvalue(mem_expr(), 0),
                    value: Box::new(int(9)),
                }),
            )),
            Span::dummy(),
        ),
        HirStmt::new(
            HirStmtKind::VariableDecl(axle_hir::stmt::HirVariableDecl {
                local: b,
                name: "b".into(),
                ty: arr_ty.clone(),
                init: Some(mem_expr()),
                mutability: Mutability::Mutable,
            }),
            Span::dummy(),
        ),
        HirStmt::new(
            HirStmtKind::Return(Some(HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                HirType::I32,
                HirExprKind::Index(axle_hir::expr::HirIndexExpr {
                    receiver: Box::new(local_ref(b, &arr_ty)),
                    idx: Box::new(int(0)),
                    idx_signedness: IndexSignedness::default(),
                    check: Stamped::synthesised_in_bounds(),
                    len_source: HirLenSource::Const(4),
                    bytes: AccessBytes::default(),
                }),
            ))),
            Span::dummy(),
        ),
    ];
    let f = HirFunction {
        name: "f".into(),
        return_type: HirType::I32,
        body: HirBlock::new(stmts, Span::dummy()),
        span: Span::dummy(),
        ..Default::default()
    };
    hir.push_function(f);
    let ctx = Context::new();
    let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
    m.verify().unwrap();
    let ir = m.ir_text();
    assert!(
        ir.contains("load %T.S, ptr %o"),
        "an element write inside the inline array field must drop the cached \
         whole-struct value, so `o.mem` reloads `o` from its slot — IR was:\n{ir}",
    );
}

/// The heap-object field variant: `h.mem` is read into `before`, then
/// `h.mem[0] = 9` writes through the same field GEP, then `h.mem` is read
/// again. The cached field load at that GEP is stale, so the second read must
/// reload instead of forwarding the array from before the write.
#[test]
fn test_index_store_into_a_heap_object_field_invalidates_the_field_load() {
    let arr_ty = inline_array_4();
    let mut hir = HirProgram::new();
    let s = hir.add_type(HirTypeDef::Struct {
        name: "S".into(),
        fields: vec![HirField {
            name: "mem".into(),
            ty: arr_ty.clone(),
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
    let handle_ty = HirType::HeapOwned(Box::new(HirType::User(s)));
    let h = LocalId::new(0);
    let before = LocalId::new(1);
    let after = LocalId::new(2);
    let mem_expr = || {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            arr_ty.clone(),
            HirExprKind::Field(HirFieldExpr {
                receiver: Box::new(local_ref(h, &handle_ty)),
                index: FieldIndex::new(0),
                origin: s,
                load_attrs: Default::default(),
                bytes: AccessBytes::default(),
                receiver_storage: Default::default(),
            }),
        )
    };
    let stmts = vec![
        HirStmt::new(
            HirStmtKind::VariableDecl(axle_hir::stmt::HirVariableDecl {
                local: h,
                name: "h".into(),
                ty: handle_ty.clone(),
                init: Some(HirExpr::new(
                    HirNodeId::new(0),
                    Span::dummy(),
                    handle_ty.clone(),
                    HirExprKind::Param(ParamId::new(0)),
                )),
                mutability: Mutability::Mutable,
            }),
            Span::dummy(),
        ),
        HirStmt::new(
            HirStmtKind::VariableDecl(axle_hir::stmt::HirVariableDecl {
                local: before,
                name: "before".into(),
                ty: arr_ty.clone(),
                init: Some(mem_expr()),
                mutability: Mutability::Mutable,
            }),
            Span::dummy(),
        ),
        HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                HirType::I32,
                HirExprKind::Assign(axle_hir::expr::HirAssignExpr {
                    target: index_lvalue(mem_expr(), 0),
                    value: Box::new(int(9)),
                }),
            )),
            Span::dummy(),
        ),
        HirStmt::new(
            HirStmtKind::VariableDecl(axle_hir::stmt::HirVariableDecl {
                local: after,
                name: "after".into(),
                ty: arr_ty.clone(),
                init: Some(mem_expr()),
                mutability: Mutability::Mutable,
            }),
            Span::dummy(),
        ),
        HirStmt::new(
            HirStmtKind::Return(Some(HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                HirType::I32,
                HirExprKind::Index(axle_hir::expr::HirIndexExpr {
                    receiver: Box::new(local_ref(after, &arr_ty)),
                    idx: Box::new(int(0)),
                    idx_signedness: IndexSignedness::default(),
                    check: Stamped::synthesised_in_bounds(),
                    len_source: HirLenSource::Const(4),
                    bytes: AccessBytes::default(),
                }),
            ))),
            Span::dummy(),
        ),
    ];
    let f = HirFunction {
        name: "f".into(),
        params: vec![HirParameter {
            id: ParamId::new(0),
            name: "p".into(),
            ty: handle_ty,
            ..Default::default()
        }],
        return_type: HirType::I32,
        body: HirBlock::new(stmts, Span::dummy()),
        span: Span::dummy(),
        ..Default::default()
    };
    hir.push_function(f);
    let ctx = Context::new();
    let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
    m.verify().unwrap();
    let ir = m.ir_text();
    let field_loads = ir
        .lines()
        .filter(|line| line.contains("%f.load") && line.contains("= load "))
        .count();
    assert!(
        field_loads >= 2,
        "an element write inside the heap object's inline array field must drop \
         the cached field load, so the second `h.mem` reloads (got {field_loads}) \
         — IR was:\n{ir}",
    );
}

/// A statement that evaluates `kind` as an expression of type `ty`.
fn expr_stmt(ty: HirType, kind: HirExprKind) -> HirStmt {
    HirStmt::new(
        HirStmtKind::Expression(HirExpr::new(HirNodeId::new(0), Span::dummy(), ty, kind)),
        Span::dummy(),
    )
}

/// `x` as a read of the first parameter, of type `ty`.
fn param_ref(ty: &HirType) -> HirExpr {
    HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        ty.clone(),
        HirExprKind::Param(ParamId::new(0)),
    )
}

/// `fn name(x : param_ty) : ret_ty { body }`. The parameter keeps its default
/// `Alloca` slot, so a write to it lands in a real alloca.
fn param_fn(name: &str, param_ty: HirType, ret_ty: HirType, body: Vec<HirStmt>) -> HirFunction {
    HirFunction {
        name: name.into(),
        params: vec![HirParameter {
            id: ParamId::new(0),
            name: "x".into(),
            ty: param_ty,
            ..Default::default()
        }],
        return_type: ret_ty.clone(),
        effective_return_type: ret_ty,
        body: HirBlock::new(body, Span::dummy()),
        span: Span::dummy(),
        ..Default::default()
    }
}

/// `fn name(arr : i32[4]) : void { body }`.
fn array_param_fn(name: &str, body: Vec<HirStmt>) -> HirFunction {
    param_fn(name, inline_array_4(), HirType::Unit, body)
}

/// `fn probe_index() : i32 { return 0; }`, the callee whose call count shows how
/// often an lvalue evaluated its index expression.
fn probe_index_fn() -> HirFunction {
    HirFunction {
        name: "probe_index".into(),
        return_type: HirType::I32,
        effective_return_type: HirType::I32,
        body: HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Return(Some(int(0))),
                Span::dummy(),
            )],
            Span::dummy(),
        ),
        span: Span::dummy(),
        ..Default::default()
    }
}

/// `probe_index()` as an index expression.
fn probe_index_call(callee: axle_hir_core::ids::FunctionId) -> HirExpr {
    HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::Call(axle_hir::expr::HirCallExpr {
            target: axle_hir::expr::HirCallTarget::Function(callee),
            args: Vec::new(),
            callee_span: Span::dummy(),
            effect: axle_hir::expr::CallEffect::default(),
        }),
    )
}

/// Lowers `hir` and returns the verified IR text.
fn verified_ir(hir: &HirProgram) -> String {
    let ctx = Context::new();
    let m = compile_hir_to_module(hir, &ctx, "t").expect("must compile");
    m.verify().expect("valid IR");
    m.ir_text()
}

/// The compound target is the parameter, so the operation reads a value that is
/// not a known constant and the instruction survives lowering.
fn compound_on_i32_param_ir(op: CompoundOp) -> String {
    let body = vec![expr_stmt(
        HirType::I32,
        HirExprKind::Compound(axle_hir::expr::HirCompoundExpr {
            exactness: Default::default(),
            op,
            target: HirLValue::Param(ParamId::new(0)),
            value: Box::new(int(1)),
        }),
    )];
    let mut hir = HirProgram::new();
    hir.push_function(param_fn("f", HirType::I32, HirType::Unit, body));
    verified_ir(&hir)
}

/// What an integer step's overflow means to the node, as a fixture states it.
#[derive(Clone, Copy)]
enum StepClaim {
    /// Exact, nothing proven: the plain operator's policy decides.
    Unproven,
    /// Exact and proven to stay inside the window.
    Proven,
    /// A wrapping intent: the result wraps.
    Wrapping,
}

impl StepClaim {
    fn safety(self) -> OverflowSafety {
        match self {
            StepClaim::Unproven => OverflowSafety::default(),
            StepClaim::Wrapping => OverflowSafety::of(ArithOverflow::Wrapping),
            StepClaim::Proven => OverflowSafety {
                meaning: ArithOverflow::Exact,
                fit: Stamped::new(
                    ArithFit::Proven,
                    PassId::ArithFit,
                    Reason::OperandsFitTheWindow,
                ),
            },
        }
    }
}

/// `x <op>= 1` on an `i32` parameter, the compound carrying `claim`.
fn compound_with_claim_ir(op: ArithOp, claim: StepClaim) -> String {
    let body = vec![expr_stmt(
        HirType::I32,
        HirExprKind::Compound(HirCompoundExpr {
            exactness: claim.safety(),
            op: CompoundOp::Arith(op),
            target: HirLValue::Param(ParamId::new(0)),
            value: Box::new(int(1)),
        }),
    )];
    let mut hir = HirProgram::new();
    hir.push_function(param_fn("f", HirType::I32, HirType::Unit, body));
    verified_ir(&hir)
}

/// `++x` on an `i32` parameter, the step carrying `claim`.
fn pre_increment_with_claim_ir(claim: StepClaim) -> String {
    let body = vec![expr_stmt(
        HirType::I32,
        HirExprKind::IncDec(HirIncDecExpr {
            exactness: claim.safety(),
            target: HirLValue::Param(ParamId::new(0)),
            op: IncDecOp::PreInc,
        }),
    )];
    let mut hir = HirProgram::new();
    hir.push_function(param_fn("f", HirType::I32, HirType::Unit, body));
    verified_ir(&hir)
}

/// A compound the engine proved in range is the flagged `add`, with no overflow
/// intrinsic and so no trap block to carry in a hot loop.
#[test]
fn test_compound_add_proven_emits_a_flagged_add_and_no_overflow_intrinsic() {
    let ir = compound_with_claim_ir(ArithOp::Add, StepClaim::Proven);
    assert!(ir.contains("add nsw i32"), "IR was:\n{ir}");
    assert!(!ir.contains("with.overflow"), "IR was:\n{ir}");
}

/// A compound nothing proved lowers as the plain operator does: the checked add
/// under a trapping policy, the plain `add` under a wrapping one.
#[test]
fn test_compound_add_unproven_lowers_as_the_plain_operator() {
    let ir = compound_with_claim_ir(ArithOp::Add, StepClaim::Unproven);
    assert_unproven_plain(&ir, "llvm.sadd.with.overflow.i32", "add i32");
    assert!(!ir.contains("add nsw i32"), "IR was:\n{ir}");
}

/// A wrapping multiply is the plain `mul`: it neither traps nor claims no-wrap.
#[test]
fn test_compound_mul_wrapping_emits_a_plain_mul() {
    let ir = compound_with_claim_ir(ArithOp::Mul, StepClaim::Wrapping);
    assert!(ir.contains("mul i32"), "IR was:\n{ir}");
    assert!(!ir.contains("mul nsw"), "IR was:\n{ir}");
    assert!(!ir.contains("with.overflow"), "IR was:\n{ir}");
}

/// A step the engine proved in range is the flagged `add`; the unproven twin
/// keeps its check.
#[test]
fn test_pre_inc_proven_emits_a_flagged_add_and_unproven_lowers_as_the_plain_operator() {
    let proven = pre_increment_with_claim_ir(StepClaim::Proven);
    assert!(proven.contains("add nsw i32"), "IR was:\n{proven}");
    assert!(!proven.contains("with.overflow"), "IR was:\n{proven}");
    let unproven = pre_increment_with_claim_ir(StepClaim::Unproven);
    assert_unproven_plain(&unproven, "llvm.sadd.with.overflow.i32", "add i32");
    assert!(!unproven.contains("add nsw i32"), "IR was:\n{unproven}");
}

/// `arr[probe_index()] += 1` must call `probe_index` once: the compound path
/// resolves its target through one `lvalue_ptr`, so the read and the write share
/// one element address. A second resolution would evaluate the index again.
#[test]
fn test_compound_index_target_evaluates_its_index_call_once() {
    let mut hir = HirProgram::new();
    let callee = hir.push_function(probe_index_fn());
    let target = HirLValue::Index {
        receiver: Box::new(param_ref(&inline_array_4())),
        idx: Box::new(probe_index_call(callee)),
        idx_signedness: IndexSignedness::default(),
        check: Stamped::synthesised_in_bounds(),
        len_source: HirLenSource::Const(4),
        bytes: AccessBytes::default(),
    };
    let body = vec![expr_stmt(
        HirType::I32,
        HirExprKind::Compound(axle_hir::expr::HirCompoundExpr {
            exactness: Default::default(),
            op: CompoundOp::Arith(ArithOp::Add),
            target,
            value: Box::new(int(1)),
        }),
    )];
    hir.push_function(array_param_fn("f", body));
    let ir = verified_ir(&hir);
    let calls = ir
        .lines()
        .filter(|line| line.contains("call") && line.contains("@probe_index("))
        .count();
    assert_eq!(calls, 1, "the index must be evaluated once — IR was:\n{ir}");
}

/// `arr[probe_index()]++` resolves its target once for the same reason as the
/// compound form: the increment's load and store name one element.
#[test]
fn test_post_inc_index_target_evaluates_its_index_call_once() {
    let mut hir = HirProgram::new();
    let callee = hir.push_function(probe_index_fn());
    let target = HirLValue::Index {
        receiver: Box::new(param_ref(&inline_array_4())),
        idx: Box::new(probe_index_call(callee)),
        idx_signedness: IndexSignedness::default(),
        check: Stamped::synthesised_in_bounds(),
        len_source: HirLenSource::Const(4),
        bytes: AccessBytes::default(),
    };
    let body = vec![expr_stmt(
        HirType::I32,
        HirExprKind::IncDec(axle_hir::expr::HirIncDecExpr {
            exactness: Default::default(),
            target,
            op: IncDecOp::PostInc,
        }),
    )];
    hir.push_function(array_param_fn("f", body));
    let ir = verified_ir(&hir);
    let calls = ir
        .lines()
        .filter(|line| line.contains("call") && line.contains("@probe_index("))
        .count();
    assert_eq!(calls, 1, "the index must be evaluated once — IR was:\n{ir}");
}

/// `--x` steps the value down, so the latch emits `sub`. A mutation that picked
/// the increment's operator for the decrement would leave `add` in its place.
#[test]
fn test_pre_dec_param_emits_sub_and_no_add() {
    let body = vec![expr_stmt(
        HirType::I32,
        HirExprKind::IncDec(axle_hir::expr::HirIncDecExpr {
            exactness: Default::default(),
            target: HirLValue::Param(ParamId::new(0)),
            op: IncDecOp::PreDec,
        }),
    )];
    let mut hir = HirProgram::new();
    hir.push_function(param_fn("f", HirType::I32, HirType::Unit, body));
    let ir = verified_ir(&hir);
    assert_unproven_plain(&ir, "llvm.ssub.with.overflow.i32", "sub i32");
    assert!(
        !ir.contains("llvm.sadd.with.overflow.i32") && !ir.contains("add i32"),
        "--x must not add — IR was:\n{ir}"
    );
}

/// `x >>= 1` on a signed slot shifts arithmetically, the same instruction
/// `x >> 1` selects for the same type.
#[test]
fn test_compound_shift_right_on_signed_slot_emits_ashr() {
    let ir = compound_on_i32_param_ir(CompoundOp::Bit(BitOp::Shr));
    assert!(ir.contains("ashr i32"), "IR was:\n{ir}");
    assert!(!ir.contains("lshr i32"), "IR was:\n{ir}");
}

/// `x >>>= 1` is the logical shift whatever the slot's signedness, so it picks
/// `lshr` even on an `i32` slot.
#[test]
fn test_compound_unsigned_shift_on_signed_slot_emits_lshr() {
    let ir = compound_on_i32_param_ir(CompoundOp::Bit(BitOp::Ushr));
    assert!(ir.contains("lshr i32"), "IR was:\n{ir}");
    assert!(!ir.contains("ashr i32"), "IR was:\n{ir}");
}

/// `x /= 2` on a `u32` slot divides unsigned: the operator reads the target's
/// signedness, not a fixed `sdiv`.
#[test]
fn test_compound_div_on_unsigned_slot_emits_udiv_not_sdiv() {
    let rhs = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::U32,
        HirExprKind::IntLiteral(3),
    );
    let body = vec![expr_stmt(
        HirType::U32,
        HirExprKind::Compound(axle_hir::expr::HirCompoundExpr {
            exactness: Default::default(),
            op: CompoundOp::Arith(ArithOp::Div),
            target: HirLValue::Param(ParamId::new(0)),
            value: Box::new(rhs),
        }),
    )];
    let mut hir = HirProgram::new();
    hir.push_function(param_fn("f", HirType::U32, HirType::Unit, body));
    let ir = verified_ir(&hir);
    assert!(ir.contains("udiv i32"), "IR was:\n{ir}");
    assert!(!ir.contains("sdiv"), "IR was:\n{ir}");
}

/// `*p = 7` on a `*i64` stores eight bytes: the store's width is the pointee's,
/// read off the operand's own pointer type.
#[test]
fn test_deref_store_writes_the_pointee_width() {
    let ptr_ty = HirType::Ptr(Some(Box::new(HirType::I64)));
    let value = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I64,
        HirExprKind::IntLiteral(7),
    );
    let body = vec![expr_stmt(
        HirType::I64,
        HirExprKind::Assign(axle_hir::expr::HirAssignExpr {
            target: HirLValue::Deref(Box::new(param_ref(&ptr_ty))),
            value: Box::new(value),
        }),
    )];
    let mut hir = HirProgram::new();
    hir.push_function(param_fn("f", ptr_ty, HirType::Unit, body));
    let ir = verified_ir(&hir);
    assert!(
        ir.contains("store i64 7"),
        "a store through `*p` must write the pointee's i64 — IR was:\n{ir}"
    );
}

/// `&*p` is `p`: the operand already is the address, so the lowering returns the
/// incoming pointer rather than loading the pointee through it.
#[test]
fn test_addr_of_deref_returns_the_pointer_without_reloading_it() {
    let ptr_ty = HirType::Ptr(Some(Box::new(HirType::I32)));
    let deref = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I32,
        HirExprKind::Deref(Box::new(param_ref(&ptr_ty))),
    );
    let addr = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        ptr_ty.clone(),
        HirExprKind::AddrOf(Box::new(deref)),
    );
    let body = vec![HirStmt::new(HirStmtKind::Return(Some(addr)), Span::dummy())];
    let mut f = param_fn("f", ptr_ty.clone(), ptr_ty, body);
    // A Direct parameter is read as its incoming value, with no reload from a slot.
    f.params[0].slot_class = SlotClass::Direct;
    let mut hir = HirProgram::new();
    hir.push_function(f);
    let ir = verified_ir(&hir);
    assert!(ir.contains("ret ptr %"), "IR was:\n{ir}");
    assert!(
        !ir.contains("load ptr"),
        "`&*p` must not load through `p` — IR was:\n{ir}"
    );
}

/// `x = 9` on a by-value parameter writes its own alloca, the slot the body's
/// later reads go through, rather than a temporary.
#[test]
fn test_assign_to_by_value_param_stores_into_its_alloca() {
    let body = vec![
        expr_stmt(
            HirType::I32,
            HirExprKind::Assign(axle_hir::expr::HirAssignExpr {
                target: HirLValue::Param(ParamId::new(0)),
                value: Box::new(int(9)),
            }),
        ),
        HirStmt::new(
            HirStmtKind::Return(Some(param_ref(&HirType::I32))),
            Span::dummy(),
        ),
    ];
    let mut hir = HirProgram::new();
    hir.push_function(param_fn("f", HirType::I32, HirType::I32, body));
    let ir = verified_ir(&hir);
    assert!(ir.contains("alloca i32"), "IR was:\n{ir}");
    assert!(
        ir.contains("store i32 9"),
        "the assignment must store 9 into the parameter's slot — IR was:\n{ir}"
    );
}
