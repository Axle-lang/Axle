//! Target-dependent output — triple, data layout, CPU attributes, probe-stack and relocation policy.

use axle_common::target::{Arch, Platform, Target};

use super::*;

/// `with_target` stamps the chosen triple onto the emitted IR rather than the
/// host's.
#[test]
fn with_target_sets_llvm_triple_on_emitted_ir() {
    use axle_hir_core::ids::HirNodeId;
    use axle_hir_core::ty::HirType;

    use axle_hir::expr::{HirExpr, HirExprKind};
    use axle_hir::program::{HirFunction, HirProgram};
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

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

    let target = Target {
        os: Platform::Linux,
        arch: Arch::Aarch64,
    };
    let ir = Compiler::new("cross")
        .with_target(target)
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
/// The triple alone is not the guarantee: LLVM reads the ABI alignment of
/// every load and store from the layout at the moment the instruction is
/// created. A module emitted under the host layout and re-pinned afterwards
/// keeps the host's alignments under a contradicting triple, which is why
/// `CodegenOptions::target` reaches `ProgramCodegen::new_with_opts`. The
/// header would show an x86 layout (`f80:128`, the `p270`/`p271` address
/// spaces) beneath `target triple = "aarch64-unknown-linux-gnu"`.
///
/// `f80` is the discriminator because an 80-bit float is x86's alone —
/// AArch64's layout has no such entry — so its presence under an AArch64
/// triple is proof the layout came from the wrong machine.
#[test]
fn with_target_sets_matching_data_layout_not_the_host_one() {
    use axle_hir_core::ids::HirNodeId;
    use axle_hir_core::ty::HirType;

    use axle_hir::expr::{HirExpr, HirExprKind};
    use axle_hir::program::{HirFunction, HirProgram};
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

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
        .with_target(Target {
            os: Platform::Linux,
            arch: Arch::Aarch64,
        })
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

/// The default CPU is the effective target's portable baseline, not the build
/// machine's, and it is stamped at **every** level. Both halves are asserted
/// here across the level ladder: a level that stamped nothing, or one that
/// stamped the host CPU, ships a binary carrying the build machine's CPU.
#[test]
fn target_attrs_default_to_the_baseline_cpu_at_every_level() {
    let mut hir = HirProgram::new();
    hir.push_function(trivial_int_return_fn("main", 0, false));

    let (host_cpu_name, _host_features) = machine::host_cpu();
    let (baseline, baseline_features) = machine::baseline_cpu(Arch::X86_64);
    assert!(
        !baseline.is_empty(),
        "the x86-64 baseline must be a named CPU"
    );
    assert_eq!(
        baseline_features,
        axle_codegen_llvm_kernel::machine::X86_64_BASELINE_FEATURES,
        "the baseline's one tuning correction must reach the machine constructor"
    );

    for level in [OptLevel::O0, OptLevel::O1, OptLevel::O2, OptLevel::O3] {
        let ir = Compiler::new("baseline_cpu")
            .with_target(Target {
                os: Platform::Linux,
                arch: Arch::X86_64,
            })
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
    hir.push_function(trivial_int_return_fn("main", 0, false));

    let ir = Compiler::new("explicit_cpu")
        .with_target(Target {
            os: Platform::Linux,
            arch: Arch::X86_64,
        })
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
    hir.push_function(trivial_int_return_fn("main", 0, false));

    let (host_cpu_name, _host_features) = machine::host_cpu();
    if host_cpu_name.is_empty() {
        return;
    }
    let ir = Compiler::new("native_cpu")
        .with_target(Target::host())
        .with_opt_level(OptLevel::O3)
        .with_native_tuning(NativeTuning::Host)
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
    hir.push_function(trivial_int_return_fn("main", 0, false));
    for (platform, arch) in [
        (Platform::Linux, Arch::X86_64),
        (Platform::Linux, Arch::Aarch64),
        (Platform::MacOs, Arch::Aarch64),
    ] {
        for level in [OptLevel::O0, OptLevel::O2] {
            let ir = Compiler::new("probe_unix")
                .with_target(Target { os: platform, arch })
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
        .with_target(Target {
            os: Platform::Windows,
            arch: Arch::X86_64,
        })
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
    use axle_codegen_llvm_kernel::ir::Context;
    use axle_codegen_llvm_kernel::module;

    fn ir_of(target: Target) -> String {
        let mut hir = HirProgram::new();
        hir.push_function(trivial_int_return_fn("main", 0, false));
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

    let unix = ir_of(Target {
        os: Platform::Linux,
        arch: Arch::X86_64,
    });
    assert!(
        unix.contains("\"probe-stack\"=\"inline-asm\""),
        "a unix bitcode artefact must probe its frames; got:\n{unix}"
    );
    let windows = ir_of(Target {
        os: Platform::Windows,
        arch: Arch::X86_64,
    });
    assert!(
        !windows.contains("\"probe-stack\""),
        "a Windows bitcode artefact relies on __chkstk; got:\n{windows}"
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
