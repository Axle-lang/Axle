//! Crate-root tests for `axle_codegen`. Extracted from `lib.rs` so
//! the public API surface (helpers + the `Compiler` re-export) stays
//! the only thing in the module's namespace at first glance.

#![cfg(test)]

use super::*;

/// Builds a minimal `fn(name) -> i32 { return 0 }` HIR function.
/// Shared by the E-4 / E-6 regression tests below — both only
/// care about the function's *declaration shape* (linkage,
/// target attrs), not its body.
fn mk_trivial_int_return_fn(name: &str, id: u32, is_native: bool) -> axle_hir::HirFunction {
    use axle_diagnostics::Span;
    use axle_hir::{
        FunctionId, HirBlock, HirExpr, HirExprKind, HirFunction, HirNodeId, HirStmt, HirStmtKind,
        HirType,
    };
    let sp = Span::dummy();
    HirFunction {
        kind: axle_hir::HirFunctionKind::Free,
        id: FunctionId::new(id),
        name: name.into(),
        params: vec![],
        return_type: HirType::I32,
        body: HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Return(Some(HirExpr::new(
                    HirNodeId::new(0),
                    sp,
                    HirType::I32,
                    HirExprKind::IntLiteral(0),
                ))),
                sp,
            )],
            sp,
        ),
        throws: vec![],
        is_async: false,
        is_native,
        locals: vec![],
        span: sp,
        fp_mode: axle_hir::FpMode::default(),
        may_throw: false,
        uses_arena: false,
        ctor_inits_all: false,
        effective_return_type: HirType::Unit,
        inline_hint: axle_hir::InlineHint::None,
        link_name: None,
    }
}

/// `compile_hir_to_ir` consumes an `HirProgram` through the
/// codegen path and produces valid IR.
///
/// Synthesises HIR directly so axle_codegen does not
/// need to dev-depend on axle_ast / axle_parser / axle_sema.
/// End-to-end coverage (AST → sema → codegen) lives in
/// `crates/axle_cli/tests/integration.rs::compile_pass_*`.
#[test]
fn compile_hir_to_ir_roundtrips_for_minimal_program() {
    use axle_diagnostics::Span;
    use axle_hir::{
        HirBlock, HirExpr, HirExprKind, HirFunction, HirNodeId, HirProgram, HirStmt, HirStmtKind,
        HirType,
    };

    let sp = Span::dummy();
    let main = HirFunction {
        name: "main".into(),
        return_type: HirType::I32,
        body: HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Return(Some(HirExpr::new(
                    HirNodeId::new(0),
                    sp,
                    HirType::I32,
                    HirExprKind::IntLiteral(0),
                ))),
                sp,
            )],
            sp,
        ),
        span: sp,
        ..Default::default()
    };
    let mut hir = HirProgram::new();
    hir.push_function(main);

    let ir = Compiler::new("hir_smoke")
        .compile_hir_to_ir_str(&hir)
        .expect("hir_codegen must produce IR");
    assert!(
        ir.contains("define"),
        "IR must define at least one function"
    );
    assert!(ir.contains("@main"), "IR must contain main");
}

/// `compile_hir_to_bitcode` accepts a raw `HirProgram` and
/// returns LLVM bitcode bytes.
#[test]
fn compile_hir_to_bitcode_emits_bitcode_magic() {
    use axle_diagnostics::Span;
    use axle_hir::{
        HirBlock, HirExpr, HirExprKind, HirFunction, HirNodeId, HirProgram, HirStmt, HirStmtKind,
        HirType,
    };

    let sp = Span::dummy();
    let main = HirFunction {
        name: "main".into(),
        return_type: HirType::I32,
        body: HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Return(Some(HirExpr::new(
                    HirNodeId::new(0),
                    sp,
                    HirType::I32,
                    HirExprKind::IntLiteral(0),
                ))),
                sp,
            )],
            sp,
        ),
        span: sp,
        ..Default::default()
    };
    let mut hir = HirProgram::new();
    hir.push_function(main);

    let bytes = Compiler::new("bc_smoke")
        .compile_hir_to_bitcode(&hir)
        .expect("bitcode emission must succeed");
    assert!(bytes.len() > 4);
    assert_eq!(
        &bytes[..4],
        &[0x42, 0x43, 0xC0, 0xDE],
        "bytes must start with LLVM bitcode magic `BC\\xc0\\xde`"
    );
}

/// `merge_bitcodes` folds an array of precompiled bitcode blobs
/// into one.
#[test]
fn merge_bitcodes_folds_multiple_blobs() {
    use axle_diagnostics::Span;
    use axle_hir::{
        HirBlock, HirExpr, HirExprKind, HirFunction, HirNodeId, HirProgram, HirStmt, HirStmtKind,
        HirType,
    };

    fn bc_for(fn_name: &str) -> Vec<u8> {
        let sp = Span::dummy();
        let f = HirFunction {
            name: fn_name.into(),
            return_type: HirType::I32,
            body: HirBlock::new(
                vec![HirStmt::new(
                    HirStmtKind::Return(Some(HirExpr::new(
                        HirNodeId::new(0),
                        sp,
                        HirType::I32,
                        HirExprKind::IntLiteral(0),
                    ))),
                    sp,
                )],
                sp,
            ),
            span: sp,
            ..Default::default()
        };
        let mut hir = HirProgram::new();
        hir.push_function(f);
        Compiler::new("one").compile_hir_to_bitcode(&hir).unwrap()
    }

    let a = bc_for("alpha");
    let b = bc_for("beta");
    let c = bc_for("gamma");
    let merged = Compiler::new("merged")
        .merge_bitcodes(&[&a, &b, &c])
        .expect("merge must succeed");
    assert_eq!(&merged[..4], &[0x42, 0x43, 0xC0, 0xDE]);

    let empty = Compiler::new("empty")
        .merge_bitcodes(&[])
        .expect("empty merge must succeed");
    assert_eq!(&empty[..4], &[0x42, 0x43, 0xC0, 0xDE]);
}

/// `Compiler::with_opt_level(O2)` runs the LLVM mid-end pass
/// pipeline. Smoke test: a function that loads its parameter
/// through the per-arg alloca that codegen emits at O0 should
/// have that alloca promoted to a register at O2 (mem2reg /
/// instcombine).
///
/// Guards the New Pass Manager invocation path
/// (`Module::run_passes("default<O2>", …)`).
#[test]
fn with_opt_level_o2_strips_redundant_alloca() {
    use axle_common::OwnershipKind;
    use axle_diagnostics::Span;
    use axle_hir::{
        HirBlock, HirExpr, HirExprKind, HirFunction, HirNodeId, HirParameter, HirProgram, HirStmt,
        HirStmtKind, HirType, ParamId,
    };

    let sp = Span::dummy();
    let echo = HirFunction {
        name: "echo".into(),
        params: vec![HirParameter {
            id: ParamId::new(0),
            name: "x".into(),
            ty: HirType::I32,
            ownership: OwnershipKind::Borrowed,
            span: sp,
            noalias: false,
            // `echo(x)` is read-only — sema's
            // `slot_class_annotate` would set Direct here, and
            // codegen must honor it. Hand-rolled fixture sets
            // it explicitly because we bypass sema.
            slot_class: axle_hir::SlotClass::Direct,
            abi_attrs: axle_hir::ParamAbiAttrs::default(),
        }],
        return_type: HirType::I32,
        body: HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Return(Some(HirExpr::new(
                    HirNodeId::new(0),
                    sp,
                    HirType::I32,
                    HirExprKind::Param(ParamId::new(0)),
                ))),
                sp,
            )],
            sp,
        ),
        span: sp,
        ..Default::default()
    };
    let mut hir = HirProgram::new();
    hir.push_function(echo);

    let unopt = Compiler::new("opt_smoke")
        .with_opt_level(OptLevel::O0)
        .compile_hir_to_ir_str(&hir)
        .expect("O0 IR must emit");
    let opt = Compiler::new("opt_smoke")
        .with_opt_level(OptLevel::O2)
        .compile_hir_to_ir_str(&hir)
        .expect("O2 IR must emit");

    // Read-only params skip the entry-block alloca at every
    // opt level (codegen pre-mem2reg, see `param_analysis`).
    // Both -O0 and -O2 produce the same alloca-free body for
    // `echo(x)`. The test now locks that invariant.
    assert!(
        !unopt.contains("alloca"),
        "O0 IR should skip alloca for read-only params; got:\n{}",
        unopt
    );
    assert!(
        !opt.contains("alloca"),
        "O2 IR must not contain alloca for echo(x); got:\n{}",
        opt
    );
}

/// `Compiler::with_target(…)` must stamp the chosen triple onto
/// the emitted IR (regression: previously defaulted to host).
#[test]
fn with_target_sets_llvm_triple_on_emitted_ir() {
    use axle_diagnostics::Span;
    use axle_hir::{
        HirBlock, HirExpr, HirExprKind, HirFunction, HirNodeId, HirProgram, HirStmt, HirStmtKind,
        HirType,
    };

    let sp = Span::dummy();
    let main = HirFunction {
        name: "main".into(),
        return_type: HirType::I32,
        body: HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Return(Some(HirExpr::new(
                    HirNodeId::new(0),
                    sp,
                    HirType::I32,
                    HirExprKind::IntLiteral(0),
                ))),
                sp,
            )],
            sp,
        ),
        span: sp,
        ..Default::default()
    };
    let mut hir = HirProgram::new();
    hir.push_function(main);

    let target = TargetSpec::new(Platform::Linux, Arch::Aarch64);
    let ir = Compiler::new("cross")
        .with_target(target.clone())
        .compile_hir_to_ir_str(&hir)
        .expect("IR emission must succeed for cross target");
    assert!(
        ir.contains(target.triple()),
        "expected `{}` in IR header; IR was:\n{}",
        target.triple(),
        ir,
    );
}

/// `link_with_stdlib` merges user module with precompiled stdlib
/// bitcode.
#[test]
fn link_with_stdlib_merges_two_modules() {
    use axle_diagnostics::Span;
    use axle_hir::{
        HirBlock, HirExpr, HirExprKind, HirFunction, HirNodeId, HirProgram, HirStmt, HirStmtKind,
        HirType,
    };

    fn one_fn_hir(name: &str) -> HirProgram {
        let sp = Span::dummy();
        let f = HirFunction {
            name: name.into(),
            return_type: HirType::I32,
            body: HirBlock::new(
                vec![HirStmt::new(
                    HirStmtKind::Return(Some(HirExpr::new(
                        HirNodeId::new(0),
                        sp,
                        HirType::I32,
                        HirExprKind::IntLiteral(0),
                    ))),
                    sp,
                )],
                sp,
            ),
            span: sp,
            ..Default::default()
        };
        let mut hir = HirProgram::new();
        hir.push_function(f);
        hir
    }

    let stdlib_hir = one_fn_hir("stdlib_helper");
    let stdlib_bc = Compiler::new("stdlib")
        .compile_hir_to_bitcode(&stdlib_hir)
        .expect("stdlib bitcode must emit");

    let user_hir = one_fn_hir("main");
    let merged = Compiler::new("main")
        .link_with_stdlib(&user_hir, &stdlib_bc)
        .expect("linker must succeed");

    assert_eq!(&merged[..4], &[0x42, 0x43, 0xC0, 0xDE]);
    assert!(merged.len() > 4);
}

/// With the `internal_linkage_default` knob on, every user fn
/// except `main` + `is_native` declarations is emitted at
/// `Linkage::Internal`.
#[test]
fn internal_linkage_default_keeps_main_external() {
    use axle_hir::HirProgram;

    let mut hir = HirProgram::new();
    hir.push_function(mk_trivial_int_return_fn("main", 0, false));
    hir.push_function(mk_trivial_int_return_fn("helper", 1, false));
    hir.push_function(mk_trivial_int_return_fn("native_shim", 2, true));

    let ir_default = Compiler::new("e4_default")
        .compile_hir_to_ir_str(&hir)
        .expect("default IR must emit");
    assert!(
        !ir_default.contains("define internal "),
        "default build must not introduce `internal` definitions; got:\n{}",
        ir_default
    );

    let ir = Compiler::new("e4_on")
        .with_internal_linkage_default(true)
        .compile_hir_to_ir_str(&hir)
        .expect("internal-default IR must emit");
    assert!(
        ir.contains("define i32 @main"),
        "main must stay External; got:\n{}",
        ir
    );
    assert!(
        ir.contains("define internal i32 @helper"),
        "helper must be internal; got:\n{}",
        ir
    );
    assert!(
        !ir.contains("internal i32 @native_shim"),
        "native FFI declaration must stay External; got:\n{}",
        ir
    );
}

/// At opt levels that enable passes, every emitted fn carries
/// `"target-cpu"` and `"target-features"` string attrs sourced
/// from the host. At `-O0` (default) no such attrs leak through —
/// unoptimised builds stay reproducible across machines.
#[test]
fn target_attrs_track_opt_level() {
    use axle_hir::HirProgram;

    let mut hir = HirProgram::new();
    hir.push_function(mk_trivial_int_return_fn("main", 0, false));

    // -O0 default — no target attrs.
    let ir_o0 = Compiler::new("e6_o0")
        .compile_hir_to_ir_str(&hir)
        .expect("O0 IR must emit");
    assert!(
        !ir_o0.contains("\"target-cpu\""),
        "O0 build must not stamp target-cpu; got:\n{}",
        ir_o0
    );
    assert!(
        !ir_o0.contains("\"target-features\""),
        "O0 build must not stamp target-features; got:\n{}",
        ir_o0
    );

    // -O2 — host CPU + features attached.
    let ir_o2 = Compiler::new("e6_o2")
        .with_opt_level(OptLevel::O2)
        .compile_hir_to_ir_str(&hir)
        .expect("O2 IR must emit");
    assert!(
        ir_o2.contains("\"target-cpu\""),
        "O2 build must stamp target-cpu on user fns; got:\n{}",
        ir_o2
    );
}
