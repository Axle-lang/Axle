//! IR-structural tests for the shared-allocation path.
//!
//! `axle_shared_alloc` **aborts** on out-of-memory (`handle_alloc_error`,
//! like `Box`/`Rc` and the arena big-alloc path), so the allocation can
//! never throw and never returns null for a live request. Codegen emits
//! **no** post-alloc `axle_has_exception` poll — the alloc folds in and
//! inlines as a native-IR leaf. A throwing *ctor* is still polled after
//! the constructor call. These tests drive `compile_hir_to_module` on a minimal
//! `HirProgram` and assert the OOM poll is absent, locking the abort-on-OOM
//! contract structurally.

use axle_common::abi::symbol;
use axle_diagnostics::Span;
use axle_hir_core::ids::{HirNodeId, ParamId};
use axle_hir_core::naming::Visibility;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::HirAllocStrategy;

use axle_hir::expr::{HirAllocation, HirExpr, HirExprKind};
use axle_hir::program::{HirField, HirFunction, HirProgram, HirTypeDef};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

use axle_codegen_llvm_kernel::ir::Context;

use crate::compile_hir_to_module;

/// Compile a `fn touch(c : shared<Cell>)` whose body both aliases
/// (`RefcountInc`) and drops (`RefcountDec`) the shared parameter, so the
/// inlined strong-count atomicrmw paths are emitted. Returns the IR text.
fn compile_refcount_roundtrip_ir() -> String {
    let mut hir = HirProgram::new();
    let cell = add_cell_class(&mut hir);
    let shared_ty = HirType::HeapShared(Box::new(HirType::User(cell)));

    let param_ref = |id: HirNodeId| {
        HirExpr::new(
            id,
            Span::dummy(),
            shared_ty.clone(),
            HirExprKind::Param(ParamId::new(0)),
        )
    };
    let inc = HirExpr::new(
        HirNodeId::new(1),
        Span::dummy(),
        shared_ty.clone(),
        HirExprKind::RefcountInc {
            nullability: Default::default(),
            class_id: Some(cell),
            inner: Box::new(param_ref(HirNodeId::new(2))),
            atomicity: Default::default(),
        },
    );
    let dec = HirExpr::new(
        HirNodeId::new(3),
        Span::dummy(),
        shared_ty.clone(),
        HirExprKind::RefcountDec {
            nullability: Default::default(),
            class_id: Some(cell),
            inner: Box::new(param_ref(HirNodeId::new(4))),
            atomicity: Default::default(),
            last_drop: Default::default(),
        },
    );
    let f = HirFunction {
        name: "touch".into(),
        params: vec![axle_hir::program::HirParameter {
            id: ParamId::new(0),
            name: "c".into(),
            ty: shared_ty.clone(),
            ..Default::default()
        }],
        return_type: HirType::Unit,
        body: HirBlock::new(
            vec![
                HirStmt::new(HirStmtKind::Expression(inc), Span::dummy()),
                HirStmt::new(HirStmtKind::Expression(dec), Span::dummy()),
            ],
            Span::dummy(),
        ),
        span: Span::dummy(),
        ..Default::default()
    };
    hir.push_function(f);

    let ctx = Context::new();
    let module = compile_hir_to_module(&hir, &ctx, "t").expect("module compiles");
    module.verify().expect("module verifies");
    module.ir_text()
}

/// The inlined strong-count bump emits an `atomicrmw add … monotonic` on the
/// shared header's `strong` field instead of a `call @axle_refcount_increment`.
#[test]
fn test_refcount_inc_emits_inline_atomicrmw_add() {
    let ir = compile_refcount_roundtrip_ir();
    assert!(
        ir.contains("atomicrmw add") && ir.contains("monotonic"),
        "RefcountInc must lower to an inline `atomicrmw add … monotonic` — IR:\n{ir}"
    );
    assert!(
        !ir.contains(&format!("call void @{}", symbol::REFCOUNT_INCREMENT)),
        "RefcountInc must not emit a runtime increment call — IR:\n{ir}"
    );
}

/// The inlined strong-count drop emits an `atomicrmw sub … release` plus the
/// `fence acquire` on the last-drop edge, and still frees via
/// `axle_shared_free` — the drop diamond is preserved — instead of a
/// `call @axle_refcount_decrement`.
#[test]
fn test_refcount_dec_emits_inline_atomicrmw_sub_and_keeps_free_diamond() {
    let ir = compile_refcount_roundtrip_ir();
    assert!(
        ir.contains("atomicrmw sub") && ir.contains("release"),
        "RefcountDec must lower to an inline `atomicrmw sub … release` — IR:\n{ir}"
    );
    assert!(
        ir.contains("fence acquire"),
        "the last-drop edge must carry an `Acquire` fence — IR:\n{ir}"
    );
    assert!(
        ir.contains(symbol::SHARED_FREE),
        "the last-drop diamond must still free via axle_shared_free — IR:\n{ir}"
    );
    assert!(
        !ir.contains(&format!("call i32 @{}", symbol::REFCOUNT_DECREMENT)),
        "RefcountDec must not emit a runtime decrement call — IR:\n{ir}"
    );
}

/// One hot-path compare; the underflow abort sits inside the release arm, which
/// is not weighted as an error path.
#[test]
fn test_refcount_dec_hot_path_is_one_compare_and_underflow_abort_is_in_the_drop_arm() {
    let ir = compile_refcount_roundtrip_ir();
    let position = |needle: &str, what: &str| {
        ir.find(needle).unwrap_or_else(|| {
            panic!(
                "{what} — IR:
{ir}"
            )
        })
    };
    let at_most_last = position(
        "%rc.dec.at_most_last = icmp ule i32",
        "the observed count is compared once, unsigned",
    );
    let drop_arm = position(
        "
rc.drop:",
        "the release arm must exist",
    );
    let underflow = position(
        "%rc.dec.underflow = icmp eq i32",
        "the underflow test must remain",
    );
    assert!(
        at_most_last < drop_arm && drop_arm < underflow,
        "the underflow test must sit inside the release arm, after the single hot compare — IR:
{ir}"
    );
    assert!(
        !ir.contains("%rc.is_zero"),
        "the second `== 1` compare on the hot path is the shape this replaced — IR:
{ir}"
    );
    assert!(
        ir.contains("!\"branch_weights\", i32 1, i32 1}"),
        "the release arm carries the neutral profile, not an error-path one — IR:
{ir}"
    );
}

/// Register `class Cell { pub(file) n : i32 }` (no ctor) and return its id.
fn add_cell_class(hir: &mut HirProgram) -> axle_hir_core::ids::TypeId {
    hir.add_type(HirTypeDef::Class {
        name: "Cell".into(),
        base: None,
        traits: vec![],
        fields: vec![HirField {
            name: "n".into(),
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
    })
}

/// `share new Cell(...)` (a throw-free ctor) lowers to `axle_shared_alloc`
/// with **no** post-allocation `axle_has_exception` poll: the alloc aborts on
/// OOM rather than raising a catchable exception, so it cannot throw.
#[test]
fn test_shared_alloc_emits_no_oom_poll() {
    let mut hir = HirProgram::new();
    let cell = add_cell_class(&mut hir);

    let alloc = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::HeapShared(Box::new(HirType::User(cell))),
        HirExprKind::SharedAlloc(HirAllocation {
            ctor: Default::default(),
            ctor_fid: None,
            ty: cell,
            args: vec![],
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
    let module = compile_hir_to_module(&hir, &ctx, "t").expect("module compiles");
    module.verify().expect("module verifies");
    let ir = module.ir_text();

    assert!(
        ir.contains(symbol::SHARED_ALLOC),
        "IR must still allocate via axle_shared_alloc — IR was:\n{}",
        ir,
    );
    assert!(
        !ir.contains(symbol::HAS_EXCEPTION),
        "a shared allocation with a throw-free ctor must not poll \
         axle_has_exception (OOM aborts) — IR was:\n{}",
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
            ctor: Default::default(),
            ctor_fid: None,
            ty: cell,
            args: vec![],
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
    let module = compile_hir_to_module(&hir, &ctx, "t").expect("module compiles");
    module.verify().expect("module verifies");
    let ir = module.ir_text();

    assert!(
        !ir.contains(symbol::HAS_EXCEPTION),
        "a plain heap allocation with no throwing ctor must not poll \
         axle_has_exception — IR was:\n{}",
        ir,
    );
}
