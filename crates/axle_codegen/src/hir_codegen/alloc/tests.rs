//! IR-structural tests for the shared-allocation OOM guard.
//!
//! `axle_shared_alloc` turns out-of-memory into a *catchable* Axle
//! exception and returns null. Codegen must poll `axle_has_exception()`
//! after every `axle_shared_alloc` so the exception propagates / is
//! caught instead of the subsequent zero-init / ctor / memcpy
//! dereferencing the null slot. These tests drive
//! `compile_hir_to_module` on a minimal `HirProgram` and assert the
//! poll is present and ordered before the dereference, locking the S2
//! fix structurally (a sample alone cannot deterministically trigger
//! OOM, so the IR shape is the regression guard).

use crate::hir_codegen::compile_hir_to_module;
use axle_common::abi::symbol;
use axle_diagnostics::Span;
use axle_hir::{
    HirAllocation, HirBlock, HirExpr, HirExprKind, HirField, HirFunction, HirNodeId, HirProgram,
    HirStmt, HirStmtKind, HirType, HirTypeDef,
};
use inkwell::context::Context;

/// Register `class Cell { n : i32 }` (no ctor) and return its id.
fn add_cell_class(hir: &mut HirProgram) -> axle_hir::TypeId {
    hir.add_type(HirTypeDef::Class {
        name: "Cell".into(),
        is_abstract: false,
        base: None,
        interfaces: vec![],
        fields: vec![HirField {
            name: "n".into(),
            ty: HirType::I32,
            span: Span::dummy(),
        }],
        methods: vec![],
        type_params: vec![],
        type_args: vec![],
        template_id: None,
        span: Span::dummy(),
    })
}

/// `new shared Cell(...)` lowers to `axle_shared_alloc` followed by a
/// post-allocation `axle_has_exception` poll — the OOM guard — before
/// any use of the returned slot.
#[test]
fn test_shared_alloc_emits_oom_exception_poll() {
    let mut hir = HirProgram::new();
    let cell = add_cell_class(&mut hir);

    let alloc = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::HeapShared(Box::new(HirType::User(cell))),
        HirExprKind::SharedAlloc(HirAllocation {
            ty: cell,
            args: vec![],
            strategy: axle_hir::HirAllocStrategy::default(),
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

    let ctx = Context::create();
    let module = compile_hir_to_module(&hir, &ctx, "t").expect("module compiles");
    module.verify().expect("module verifies");
    let ir = module.print_to_string().to_string();

    let alloc_pos = ir
        .find(symbol::SHARED_ALLOC)
        .expect("IR must call axle_shared_alloc");
    let poll_pos = ir
        .find(symbol::HAS_EXCEPTION)
        .expect("IR must poll axle_has_exception after the shared allocation");
    assert!(
        poll_pos > alloc_pos,
        "the OOM poll must come AFTER axle_shared_alloc — IR was:\n{}",
        ir,
    );
}

/// The non-shared tiers do not raise a catchable exception on
/// allocation failure, so no spurious poll is attached to a plain
/// `new Cell(...)` heap allocation.
#[test]
fn test_heap_alloc_emits_no_oom_exception_poll() {
    let mut hir = HirProgram::new();
    let cell = add_cell_class(&mut hir);

    let alloc = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::HeapOwned(Box::new(HirType::User(cell))),
        HirExprKind::HeapAlloc(HirAllocation {
            ty: cell,
            args: vec![],
            strategy: axle_hir::HirAllocStrategy::default(),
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

    let ctx = Context::create();
    let module = compile_hir_to_module(&hir, &ctx, "t").expect("module compiles");
    module.verify().expect("module verifies");
    let ir = module.print_to_string().to_string();

    assert!(
        !ir.contains(symbol::HAS_EXCEPTION),
        "a plain heap allocation with no throwing ctor must not poll \
         axle_has_exception — IR was:\n{}",
        ir,
    );
}
