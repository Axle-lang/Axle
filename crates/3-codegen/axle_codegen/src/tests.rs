//! Crate-root tests for `axle_codegen`. Extracted from `lib.rs` so
//! the public API surface (helpers + the `Compiler` re-export) stays
//! the only thing in the module's namespace at first glance.

use axle_diagnostics::Span;
use axle_hir::{HirBlock, HirFunction, HirProgram, HirType, ParamAbiAttrs, SlotClass, Stamped};

use axle_codegen_kernel::machine;
use axle_codegen_kernel::machine::Reloc;

use super::*;

/// Builds a minimal `fn(name) -> i32 { return 0 }` HIR function.
/// Shared by the declaration-shape tests below — both only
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
        id: FunctionId::new(id),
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
        is_native,
        ..Default::default()
    }
}

/// `compile_hir_to_ir` consumes an `HirProgram` through the
/// codegen path and produces valid IR.
///
/// Synthesises HIR directly so axle_codegen does not
/// need to dev-depend on axle_ast / axle_parser / axle_sema.
/// End-to-end coverage (AST → sema → codegen) lives in
/// `crates/6-tools/axle_cli/tests/integration.rs::compile_pass_*`.
#[test]
fn compile_hir_to_ir_roundtrips_for_minimal_program() {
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

/// End-to-end wiring for return-position `noalias`: a `HirFunction` whose
/// sema stamp `returns_fresh_alloc` is set emits `noalias` (plus
/// `nonnull` / `noundef`) on its owned-pointer return slot through the
/// real `declare` path, and the module verifies. Proves `declare.rs`
/// reads the field — not just the isolated `return_attrs::plan`. The
/// pre-opt `compile_hir_to_ir_str` path (internal-linkage default off, no
/// inliner) keeps `@make` out of line so the attribute is observable.
#[test]
fn returns_fresh_alloc_stamps_return_noalias_end_to_end() {
    use axle_hir::{HirBlock, HirFunction, HirProgram, HirType};

    let sp = Span::dummy();
    let make = HirFunction {
        name: "make".into(),
        return_type: HirType::HeapOwned(Box::new(HirType::I64)),
        returns_fresh_alloc: Stamped::conservative(true),
        body: HirBlock::new(vec![], sp),
        span: sp,
        ..Default::default()
    };
    let mut hir = HirProgram::new();
    hir.push_function(make);

    let ir = Compiler::new("fresh_noalias")
        .compile_hir_to_ir_str(&hir)
        .expect("hir_codegen must produce IR");
    // Assert on the `@make` define line specifically — the module's
    // `malloc` declaration carries its own `noalias`, so a whole-module
    // `contains` would be trivially true.
    let make_def = ir
        .lines()
        .find(|l| l.trim_start().starts_with("define") && l.contains("@make"))
        .expect("IR must define @make out of line");
    assert!(
        make_def.contains("noalias")
            && make_def.contains("nonnull")
            && make_def.contains("noundef"),
        "a returns_fresh_alloc factory must carry noalias/nonnull/noundef; got:\n{make_def}"
    );
}

/// The negative half: an owned-pointer return whose `returns_fresh_alloc`
/// stamp is clear (a move-through / interior return) keeps the nullness
/// attributes but must NOT carry `noalias` — the returned pointer may
/// alias the caller's storage, so a `noalias` there would miscompile.
#[test]
fn no_fresh_alloc_stamp_omits_return_noalias_end_to_end() {
    let sp = Span::dummy();
    let identity = HirFunction {
        name: "identity".into(),
        return_type: HirType::HeapOwned(Box::new(HirType::I64)),
        returns_fresh_alloc: Stamped::conservative(false),
        body: HirBlock::new(vec![], sp),
        span: sp,
        ..Default::default()
    };
    let mut hir = HirProgram::new();
    hir.push_function(identity);

    let ir = Compiler::new("no_fresh_noalias")
        .compile_hir_to_ir_str(&hir)
        .expect("hir_codegen must produce IR");
    // Inspect the `@identity` define line specifically (the module's
    // `malloc` declare carries an unrelated `noalias`).
    let id_def = ir
        .lines()
        .find(|l| l.trim_start().starts_with("define") && l.contains("@identity"))
        .expect("IR must define @identity out of line");
    assert!(
        !id_def.contains("noalias"),
        "a non-fresh owned-pointer return must not carry noalias; got:\n{id_def}"
    );
    assert!(
        id_def.contains("nonnull"),
        "expected nonnull; got:\n{id_def}"
    );
}

/// `compile_hir_to_bitcode` accepts a raw `HirProgram` and
/// returns LLVM bitcode bytes.
#[test]
fn compile_hir_to_bitcode_emits_bitcode_magic() {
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
/// pipeline. Smoke test: a parameter bound to an entry-block
/// alloca at O0 (its `slot_class` is `Alloca`) has that alloca
/// promoted to a register at O2 (mem2reg), so the `-O0` module
/// keeps the alloca the `-O2` module drops.
///
/// Guards the New Pass Manager invocation path
/// (`Module::run_passes("default<O2>", …)`). The two levels must
/// answer differently — a body that skipped the alloca at both
/// would red here, which is what tells a real promotion from a
/// pass that never ran.
#[test]
fn with_opt_level_o2_strips_redundant_alloca() {
    use axle_common::OwnershipKind;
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
            // A mutable / address-taken param: sema's
            // `slot_class` would stamp Alloca here, and codegen must
            // honor it with an entry-block alloca that `-O2`
            // mem2reg then promotes. Hand-rolled fixture sets it
            // explicitly because we bypass sema.
            slot_class: SlotClass::Alloca,
            abi_attrs: ParamAbiAttrs::default(),
            container_move: Default::default(),
            rc_convention: Default::default(),
            nullability: Default::default(),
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

    // The `slot_class` stamp decides the entry-block alloca before
    // any pass runs, so `-O0` keeps it; `-O2` runs mem2reg and drops
    // it. The contrast is the point: an alloca missing at `-O0` means
    // the fixture never forced one, and one left at `-O2` means the
    // optimiser never ran.
    assert!(
        unopt.contains("alloca"),
        "O0 IR must keep the entry-block alloca for an Alloca param; got:\n{}",
        unopt
    );
    assert!(
        !opt.contains("alloca"),
        "O2 IR must promote the alloca away for echo(x); got:\n{}",
        opt
    );
}

/// `Compiler::with_target(…)` must stamp the chosen triple onto
/// the emitted IR; guards that the target stays explicit rather than
/// falling back to the host default.
#[test]
fn with_target_sets_llvm_triple_on_emitted_ir() {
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

/// A cross target's module must carry **that target's** data layout, not
/// the host's.
///
/// The triple alone is not the guarantee: the layout is what LLVM reads
/// the ABI alignment of every load and store from, at the moment the
/// instruction is created. A module emitted under the host layout and
/// re-pinned to the target's afterwards keeps the host's alignments under
/// a triple that contradicts them — which is exactly what happened until
/// `CodegenOptions::target` reached `ProgramCodegen::new_with_opts`. The
/// symptom was visible in the header: an x86 layout (`f80:128`, the
/// `p270`/`p271` address spaces) beneath `target triple =
/// "aarch64-unknown-linux-gnu"`.
///
/// `f80` is the discriminator because an 80-bit float is x86's alone —
/// AArch64's layout has no such entry — so its presence under an AArch64
/// triple is proof the layout came from the wrong machine.
#[test]
fn with_target_sets_matching_data_layout_not_the_host_one() {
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

    let ir = Compiler::new("cross_layout")
        .with_target(TargetSpec::new(Platform::Linux, Arch::Aarch64))
        .compile_hir_to_ir_str(&hir)
        .expect("IR emission must succeed for cross target");
    let layout = ir
        .lines()
        .find(|l| l.starts_with("target datalayout"))
        .expect("the emitted module must declare a data layout");

    assert!(
        !layout.contains("f80"),
        "an AArch64 module carries the x86 data layout — the IR was emitted \
         under the host's alignments: {layout}"
    );
    assert!(
        layout.contains("i8:8:32"),
        "expected AArch64's own layout (it promotes `i8` / `i16` alignment); \
         got: {layout}"
    );
}

/// `link_with_stdlib` merges user module with precompiled stdlib
/// bitcode.
#[test]
fn link_with_stdlib_merges_two_modules() {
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
        ir.contains("define internal fastcc i32 @helper"),
        "helper must be internal (and fastcc — an internal, non-address-taken free fn); got:\n{}",
        ir
    );
    assert!(
        !ir.contains("internal i32 @native_shim"),
        "native FFI declaration must stay External; got:\n{}",
        ir
    );
}

/// `fastcc` is stamped on an internal, non-address-taken free function's
/// `define` AND its direct `call` site, symmetrically; a function marked
/// address-taken (standing in for a `trait_dispatch_rows` member, reached by
/// trait dispatch with `ccc`) stays `ccc` on both sides. A decl↔call
/// convention mismatch would fail the `module.verify()` every emit entry point
/// runs, so a clean emit is itself part of the assertion.
///
/// Read on the module as codegen wrote it: the default `-O1` pipeline's
/// cost-model inliner folds this trivial internal `helper` into its only
/// caller and drops the now-dead definition, so the convention is a fact of the
/// emitted module rather than of what survives the optimiser.
#[test]
fn fastcc_is_stamped_symmetrically_as_codegen_emits_it() {
    use axle_hir::{
        CallEffect, FunctionId, HirBlock, HirCallExpr, HirCallTarget, HirExpr, HirExprKind,
        HirFunction, HirNodeId, HirProgram, HirStmt, HirStmtKind, HirType,
    };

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

    // id 0: leaf free helper — fastcc-eligible.
    let helper = mk_trivial_int_return_fn("helper", 0, false);
    // id 1: a free function standing in for a trait vtable member.
    let worker = mk_trivial_int_return_fn("worker", 1, false);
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
    // Simulate sema's `address_taken` stamp: `worker` sits in a vtable
    // slot, so codegen keeps it `ccc`.
    hir.address_taken.insert(FunctionId::new(1));

    let ir = Compiler::new("fastcc_sym")
        .with_internal_linkage_default(true)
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
        "an address-taken function must not be fastcc anywhere; got:\n{ir}"
    );
}

/// The default CPU is the effective target's portable baseline, not the build
/// machine's, and it is stamped at **every** level. Both halves are asserted
/// here across the level ladder: a level that stamped nothing, or one that
/// stamped the host CPU, ships a binary carrying the build machine's CPU.
#[test]
fn target_attrs_default_to_the_baseline_cpu_at_every_level() {
    let mut hir = HirProgram::new();
    hir.push_function(mk_trivial_int_return_fn("main", 0, false));

    let (host_cpu_name, _host_features) = machine::host_cpu();
    let (baseline, baseline_features) = machine::baseline_cpu(Arch::X86_64);
    assert!(
        !baseline.is_empty(),
        "the x86-64 baseline must be a named CPU"
    );
    assert!(
        baseline_features.is_empty(),
        "a baseline CPU implies its own features; none is spelled"
    );

    for level in [OptLevel::O0, OptLevel::O1, OptLevel::O2, OptLevel::O3] {
        let ir = Compiler::new("baseline_cpu")
            .with_target(TargetSpec::new(Platform::Linux, Arch::X86_64))
            .with_opt_level(level)
            .compile_hir_to_ir_str(&hir)
            .expect("IR must emit");
        assert!(
            ir.contains(&format!("\"target-cpu\"=\"{baseline}\"")),
            "{level:?} must stamp the baseline CPU `{baseline}`; got:\n{ir}"
        );
        // The host name is the same string only on a host whose CPU *is* the
        // baseline (a generic VM); that half is vacuous there, not skipped.
        if host_cpu_name != baseline {
            assert!(
                !ir.contains(&format!("\"target-cpu\"=\"{host_cpu_name}\"")),
                "{level:?} must not stamp the build machine's CPU `{host_cpu_name}`; got:\n{ir}"
            );
        }
    }
}

/// An explicit `--target-cpu` still wins over the baseline, at every level.
#[test]
fn target_attrs_explicit_cpu_override_still_wins() {
    let mut hir = HirProgram::new();
    hir.push_function(mk_trivial_int_return_fn("main", 0, false));

    let ir = Compiler::new("explicit_cpu")
        .with_target(TargetSpec::new(Platform::Linux, Arch::X86_64))
        .with_opt_level(OptLevel::O3)
        .with_target_cpu_attrs(Some("znver3".to_string()), None)
        .compile_hir_to_ir_str(&hir)
        .expect("IR must emit");
    assert!(
        ir.contains("\"target-cpu\"=\"znver3\""),
        "an explicit --target-cpu must win over the baseline; got:\n{ir}"
    );
}

/// `--target-cpu native` is the proved escape hatch back to the build machine:
/// the host CPU name reaches the per-fn attribute. The host target is used so
/// the request is admissible; on a cross target it is refused by design.
#[test]
fn target_attrs_native_request_tunes_for_the_host() {
    let mut hir = HirProgram::new();
    hir.push_function(mk_trivial_int_return_fn("main", 0, false));

    let (host_cpu_name, _host_features) = machine::host_cpu();
    if host_cpu_name.is_empty() {
        return;
    }
    let ir = Compiler::new("native_cpu")
        .with_target(TargetSpec::host())
        .with_opt_level(OptLevel::O3)
        .with_native_tuning(true)
        .compile_hir_to_ir_str(&hir)
        .expect("IR must emit");
    assert!(
        ir.contains(&format!("\"target-cpu\"=\"{host_cpu_name}\"")),
        "`--target-cpu native` must stamp the host CPU `{host_cpu_name}`; got:\n{ir}"
    );
}

/// Every function emitted for a unix target probes its frame at every
/// optimisation level, so a prologue cannot step over a task stack's guard
/// page. A Windows target carries no attribute: `__chkstk` is the same walk.
#[test]
fn test_probe_stack_is_stamped_on_unix_targets_only() {
    let mut hir = HirProgram::new();
    hir.push_function(mk_trivial_int_return_fn("main", 0, false));
    for (platform, arch) in [
        (Platform::Linux, Arch::X86_64),
        (Platform::Linux, Arch::Aarch64),
        (Platform::MacOs, Arch::Aarch64),
    ] {
        for level in [OptLevel::O0, OptLevel::O2] {
            let ir = Compiler::new("probe_unix")
                .with_target(TargetSpec::new(platform, arch))
                .with_opt_level(level)
                .compile_hir_to_ir_str(&hir)
                .expect("IR must emit for a unix target");
            assert!(
                ir.contains("\"probe-stack\"=\"inline-asm\""),
                "{platform:?}/{arch:?} at {level:?} must probe its frames; got:\n{ir}"
            );
        }
    }
    let ir = Compiler::new("probe_windows")
        .with_target(TargetSpec::new(Platform::Windows, Arch::X86_64))
        .compile_hir_to_ir_str(&hir)
        .expect("IR must emit for a Windows target");
    assert!(
        !ir.contains("\"probe-stack\""),
        "a Windows target relies on __chkstk; got:\n{ir}"
    );
}

/// The bitcode path never reaches the post-link pass, and its artefact is what
/// `--emit bitcode` hands a foreign linker, so it stamps the probe itself: with
/// no declaration-time stamp, this is the one place its bodies get it.
#[test]
fn test_probe_stack_is_stamped_on_emitted_bitcode_for_unix_targets_only() {
    use axle_codegen_kernel::ir::Context;
    use axle_codegen_kernel::module;

    fn ir_of(target: TargetSpec) -> String {
        let mut hir = HirProgram::new();
        hir.push_function(mk_trivial_int_return_fn("main", 0, false));
        let bytes = Compiler::new("probe_bc")
            .with_target(target)
            .compile_hir_to_bitcode(&hir)
            .expect("bitcode must emit");
        let ctx = Context::new();
        let readback = ctx.open_module("probe_bc_readback");
        module::link_bitcode_module(&readback, &ctx, &bytes, "probe_bc")
            .expect("the emitted bitcode must parse back");
        readback.ir_text()
    }

    let unix = ir_of(TargetSpec::new(Platform::Linux, Arch::X86_64));
    assert!(
        unix.contains("\"probe-stack\"=\"inline-asm\""),
        "a unix bitcode artefact must probe its frames; got:\n{unix}"
    );
    let windows = ir_of(TargetSpec::new(Platform::Windows, Arch::X86_64));
    assert!(
        !windows.contains("\"probe-stack\""),
        "a Windows bitcode artefact relies on __chkstk; got:\n{windows}"
    );
}

/// A corrupt bitcode blob handed to `merge_bitcodes` must surface a
/// typed parse error, not a panic — the error-path counterpart of
/// `merge_bitcodes_folds_multiple_blobs`.
#[test]
fn test_merge_bitcodes_corrupt_blob_returns_parse_error() {
    // Nul-terminated so the buffer constructor accepts it and the bitcode
    // parser — not the constructor — is what rejects it.
    let garbage: &[u8] = &[0, 1, 2, 3, 0];
    let result = Compiler::new("corrupt").merge_bitcodes(&[garbage]);
    assert!(
        result.is_err(),
        "a corrupt bitcode blob must fail to parse, not panic"
    );
}

/// A corrupt stdlib bitcode blob handed to `link_with_stdlib` must
/// surface a typed parse error.
#[test]
fn test_link_with_stdlib_corrupt_bitcode_returns_parse_error() {
    let mut hir = HirProgram::new();
    hir.push_function(mk_trivial_int_return_fn("main", 0, false));
    let garbage: &[u8] = &[0, 1, 2, 3, 0];
    let result = Compiler::new("corrupt_stdlib").link_with_stdlib(&hir, garbage);
    assert!(
        result.is_err(),
        "a corrupt stdlib bitcode blob must fail to parse, not panic"
    );
}

/// The compiler's relocation policy defaults to PIC — the position-
/// independent model every machine ctor (pass, generic, object emit)
/// shares through `reloc_mode`. A silent flip would change the
/// relocation model of every emitted binary.
#[test]
fn test_compiler_reloc_mode_defaults_to_pic() {
    assert_eq!(
        Compiler::new("reloc_probe").reloc_mode(),
        Reloc::Pic,
        "the default relocation model must be PIC"
    );
    // The kernel default the machine sites read must agree — the single
    // source of truth for the relocation model.
    assert_eq!(machine::DEFAULT_RELOC, Reloc::Pic);
}
