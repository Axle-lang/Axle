//! Integration tests for the assignment family — `=`,
//! compound (`+=`), increment / decrement, deref. Each test
//! drives `compile_hir_to_module` on a minimal `HirProgram`
//! and inspects the produced IR.

use crate::hir_codegen::compile_hir_to_module;
use axle_diagnostics::Span;
use axle_hir::{
    ArithOp, BitOp, CompoundOp, HirBlock, HirExpr, HirExprKind, HirFunction, HirLValue, HirNodeId,
    HirProgram, HirStmt, HirStmtKind, HirType, IncDecOp, LocalId,
};
use inkwell::context::Context;

fn int(v: i64) -> HirExpr {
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
            HirStmtKind::VariableDecl(axle_hir::HirVariableDecl {
                local,
                name: "x".into(),
                ty: HirType::I32,
                init: Some(int(0)),
                mutability: axle_common::Mutability::Mutable,
            }),
            Span::dummy(),
        ),
        HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                HirType::I32,
                HirExprKind::Assign(axle_hir::HirAssignExpr {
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
    let ctx = Context::create();
    let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
    m.verify().unwrap();
}

#[test]
fn compound_add_assign_compiles() {
    // fn f() : i32 { let x : i32 = 1; x += 2; return x; }
    let local = LocalId::new(0);
    let stmts = vec![
        HirStmt::new(
            HirStmtKind::VariableDecl(axle_hir::HirVariableDecl {
                local,
                name: "x".into(),
                ty: HirType::I32,
                init: Some(int(1)),
                mutability: axle_common::Mutability::Mutable,
            }),
            Span::dummy(),
        ),
        HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                HirType::I32,
                HirExprKind::Compound(axle_hir::HirCompoundExpr {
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
    let ctx = Context::create();
    let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
    m.verify().unwrap();
    let ir = m.print_to_string().to_string();
    // F1 regression: the compound read must consume the slot's pending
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
            HirStmtKind::VariableDecl(axle_hir::HirVariableDecl {
                local,
                name: "x".into(),
                ty: HirType::I32,
                init: Some(int(12)),
                mutability: axle_common::Mutability::Mutable,
            }),
            Span::dummy(),
        ),
        HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                HirType::I32,
                HirExprKind::Compound(axle_hir::HirCompoundExpr {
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
    let ctx = Context::create();
    let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
    m.verify().unwrap();
    let ir = m.print_to_string().to_string();
    assert!(
        ir.contains("or i32"),
        "compound `|=` must lower to an `or i32` — IR was:\n{}",
        ir
    );
}

#[test]
fn assign_to_field_of_heap_pointer_compiles() {
    // struct Point { x: i32 }; fn f(p : &Point) : void {
    //   p.x = 42;
    // }
    use axle_common::OwnershipKind;
    use axle_hir::{HirField, HirParameter, HirTypeDef, ParamId, TypeId};
    let point_id = TypeId::new(0);
    let p_param = ParamId::new(0);
    let body = vec![HirStmt::new(
        HirStmtKind::Expression(HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Assign(axle_hir::HirAssignExpr {
                target: HirLValue::Field {
                    receiver: Box::new(HirExpr::new(
                        HirNodeId::new(0),
                        Span::dummy(),
                        HirType::HeapOwned(Box::new(HirType::User(point_id))),
                        HirExprKind::Param(p_param),
                    )),
                    index: 0,
                    origin: point_id,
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
            slot_class: axle_hir::SlotClass::default(),
            abi_attrs: axle_hir::ParamAbiAttrs::default(),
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
        }],
        implements: vec![],
        span: Span::dummy(),
    });
    hir.push_function(f);
    let ctx = Context::create();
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
    use axle_hir::{HirField, HirFieldInit, HirTypeDef};
    let mut hir = HirProgram::new();
    let point_id = hir.add_type(HirTypeDef::Struct {
        name: "Point".into(),
        fields: vec![
            HirField {
                name: "x".into(),
                ty: HirType::I32,
                span: Span::dummy(),
            },
            HirField {
                name: "y".into(),
                ty: HirType::I32,
                span: Span::dummy(),
            },
        ],
        implements: vec![],
        span: Span::dummy(),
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
            HirStmtKind::VariableDecl(axle_hir::HirVariableDecl {
                local: p,
                name: "p".into(),
                ty: HirType::User(point_id),
                init: Some(HirExpr::new(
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
                )),
                mutability: axle_common::Mutability::Mutable,
            }),
            Span::dummy(),
        ),
        HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                HirType::I32,
                HirExprKind::Assign(axle_hir::HirAssignExpr {
                    target: HirLValue::Field {
                        receiver: Box::new(local_p()),
                        index: 0,
                        origin: point_id,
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
                HirExprKind::Field(axle_hir::HirFieldExpr {
                    receiver: Box::new(local_p()),
                    index: 0,
                    origin: point_id,
                    load_attrs: Default::default(),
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
    let ctx = Context::create();
    let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
    m.verify().unwrap();
    let ir = m.print_to_string().to_string();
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
            HirStmtKind::VariableDecl(axle_hir::HirVariableDecl {
                local,
                name: "x".into(),
                ty: HirType::I32,
                init: Some(int(0)),
                mutability: axle_common::Mutability::Mutable,
            }),
            Span::dummy(),
        ),
        HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                HirType::I32,
                HirExprKind::IncDec(axle_hir::HirIncDecExpr {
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
    let ctx = Context::create();
    let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
    m.verify().unwrap();
    let ir = m.print_to_string().to_string();
    // F1 regression: `x++` must consume the slot's pending store. The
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
/// at -O1+ mem2reg + GVN already produce this shape, but at -O0
/// the unoptimised IR was paying the round-trip on every
/// assignment-then-read pair.
#[test]
fn store_forward_skips_reload_in_same_block() {
    // fn f() : i32 { let x : i32 = 0; x = 7; return x; }
    let local = LocalId::new(0);
    let stmts = vec![
        HirStmt::new(
            HirStmtKind::VariableDecl(axle_hir::HirVariableDecl {
                local,
                name: "x".into(),
                ty: HirType::I32,
                init: Some(int(0)),
                mutability: axle_common::Mutability::Mutable,
            }),
            Span::dummy(),
        ),
        HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                HirType::I32,
                HirExprKind::Assign(axle_hir::HirAssignExpr {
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
    let ctx = Context::create();
    let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
    m.verify().unwrap();
    let ir = m.print_to_string().to_string();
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
            HirStmtKind::VariableDecl(axle_hir::HirVariableDecl {
                local,
                name: "x".into(),
                ty: HirType::I32,
                init: Some(int(42)),
                mutability: axle_common::Mutability::Mutable,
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
    let ctx = Context::create();
    let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
    m.verify().unwrap();
    let ir = m.print_to_string().to_string();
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
    let assign = |v: i64| {
        HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                HirType::I32,
                HirExprKind::Assign(axle_hir::HirAssignExpr {
                    target: HirLValue::Local(local),
                    value: Box::new(int(v)),
                }),
            )),
            Span::dummy(),
        )
    };
    let stmts = vec![
        HirStmt::new(
            HirStmtKind::VariableDecl(axle_hir::HirVariableDecl {
                local,
                name: "x".into(),
                ty: HirType::I32,
                init: Some(int(1)),
                mutability: axle_common::Mutability::Mutable,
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
    let ctx = Context::create();
    let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
    m.verify().unwrap();
    let ir = m.print_to_string().to_string();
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
