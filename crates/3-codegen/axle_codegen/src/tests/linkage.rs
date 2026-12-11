//! Linkage and calling-convention stamping on the declarations codegen emits.

use axle_hir_core::verdict::CallConvention;

use super::*;

/// With the `internal_linkage_default` knob on, every user fn
/// except `main` + `is_native` declarations is emitted at
/// `Linkage::Internal`.
#[test]
fn internal_linkage_default_keeps_main_external() {
    use axle_hir::program::HirProgram;

    let mut hir = HirProgram::new();
    hir.push_function(trivial_int_return_fn("main", 0, false));
    // Stamped as sema's `call_convention` stamps an internal free function.
    let mut helper = trivial_int_return_fn("helper", 1, false);
    helper.set_call_convention(CallConvention::Fast);
    hir.push_function(helper);
    hir.push_function(trivial_int_return_fn("native_shim", 2, true));

    let ir_default = Compiler::new("e4_default")
        .compile_hir_to_ir_str(&hir)
        .expect("default IR must emit");
    assert!(
        !ir_default.contains("define internal "),
        "default build must not introduce `internal` definitions; got:\n{}",
        ir_default
    );

    let ir = Compiler::new("e4_on")
        .with_internal_linkage_default(DefaultLinkage::Internal)
        .compile_hir_to_ir_str(&hir)
        .expect("internal-default IR must emit");
    assert!(
        ir.contains("define i32 @main"),
        "main must stay External; got:\n{}",
        ir
    );
    assert!(
        ir.contains("define internal fastcc i32 @helper"),
        "helper must be internal (and fastcc — its stamp, on an internal body); got:\n{}",
        ir
    );
    assert!(
        !ir.contains("internal i32 @native_shim"),
        "native FFI declaration must stay External; got:\n{}",
        ir
    );
}

/// `fastcc` is stamped on the `define` AND the direct `call` site of a function
/// sema granted [`CallConvention::Fast`], symmetrically; a function left on
/// [`CallConvention::C`] (standing in for a `trait_dispatch_rows` member,
/// reached by trait dispatch with `ccc`) stays `ccc` on both sides. A decl↔call
/// convention mismatch would fail the `module.verify()` every emit entry point
/// runs, so a clean emit is itself part of the assertion.
///
/// Read on the module as codegen wrote it: the default `-O1` pipeline's
/// cost-model inliner folds this trivial internal `helper` into its only
/// caller and drops the now-dead definition, so the convention is a fact of the
/// emitted module rather than of what survives the optimiser.
#[test]
fn fastcc_is_stamped_symmetrically_as_codegen_emits_it() {
    use axle_hir_core::ids::{FunctionId, HirNodeId};
    use axle_hir_core::ty::HirType;

    use axle_hir::expr::{CallEffect, HirCallExpr, HirCallTarget, HirExpr, HirExprKind};
    use axle_hir::program::{HirFunction, HirProgram};
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

    let sp = Span::dummy();
    let call = |callee: u32| {
        HirExpr::new(
            HirNodeId::new(0),
            sp,
            HirType::I32,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(callee)),
                args: vec![],
                callee_span: sp,
                effect: CallEffect::default(),
            }),
        )
    };

    // id 0: leaf free helper — granted fastcc.
    let mut helper = trivial_int_return_fn("helper", 0, false);
    helper.set_call_convention(CallConvention::Fast);
    // id 1: a free function standing in for a trait vtable member.
    let worker = trivial_int_return_fn("worker", 1, false);
    // id 2: main calls worker as a statement, helper in the return — both
    // call sites are emitted so their conventions can be checked.
    let main = HirFunction {
        id: FunctionId::new(2),
        name: "main".into(),
        return_type: HirType::I32,
        body: HirBlock::new(
            vec![
                HirStmt::new(HirStmtKind::Expression(call(1)), sp),
                HirStmt::new(HirStmtKind::Return(Some(call(0))), sp),
            ],
            sp,
        ),
        span: sp,
        ..Default::default()
    };

    let mut hir = HirProgram::new();
    hir.push_function(helper);
    hir.push_function(worker);
    hir.push_function(main);
    // `worker` sits in a vtable slot, so sema leaves it on the C convention:
    // the default stamp.

    let ir = Compiler::new("fastcc_sym")
        .with_internal_linkage_default(DefaultLinkage::Internal)
        .compile_hir_to_ir_str_raw(&hir)
        .expect("IR must emit and verify");

    // Leaf helper: fastcc on both the define and its call site.
    assert!(
        ir.contains("define internal fastcc i32 @helper"),
        "helper define must be fastcc; got:\n{ir}"
    );
    assert!(
        ir.contains("call fastcc i32 @helper"),
        "the call to helper must be fastcc; got:\n{ir}"
    );
    // Address-taken worker: ccc (no fastcc) on both the define and call.
    assert!(
        ir.contains("define internal i32 @worker"),
        "worker define must stay ccc; got:\n{ir}"
    );
    assert!(
        !ir.contains("fastcc i32 @worker"),
        "a function left on the C convention must not be fastcc anywhere; got:\n{ir}"
    );
}
