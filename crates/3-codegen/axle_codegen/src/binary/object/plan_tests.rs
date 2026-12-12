//! Unit tests of the `plan` module.

use axle_codegen_llvm_kernel::machine;

use super::*;

/// `TargetCpu::default()` keeps the generic CPU — an accidental
/// flip to `Native` would silently change reproducibility for
/// every caller of `module_to_binary` (which forwards the
/// default).
#[test]
fn test_default_target_cpu_is_generic() {
    assert_eq!(TargetCpu::default(), TargetCpu::Generic);
}

/// The object constructor names the artefact the linker expects. A caller
/// that has to spell `EmitFormat` itself is a caller that can spell the
/// wrong one, and lld's complaint about the result would name neither.
#[test]
fn test_object_constructor_asks_for_an_object_file() {
    let object = ObjectEmit::object(
        MachineSource::Build {
            cpu: TargetCpu::Generic,
            opt: OptLevel::None,
            reloc: machine::DEFAULT_RELOC,
        },
        None,
    );
    assert!(matches!(object.file_type, EmitFormat::Object));
}

use std::ptr;

use axle_common::target::{Arch, Platform};

fn host_machine() -> Machine {
    machine::build_machine(
        machine::host_triple(),
        "generic",
        "",
        OptLevel::None,
        Reloc::Pic,
    )
    .expect("a machine for the host triple must build")
}

/// The build request travels into the emit unchanged: a swapped field
/// would build the machine for a different CPU or relocation model than
/// the caller asked for, and the linker would be told another story.
#[test]
fn test_object_keeps_the_build_request_fields_apart() {
    let object = ObjectEmit::object(
        MachineSource::Build {
            cpu: TargetCpu::Native,
            opt: OptLevel::Aggressive,
            reloc: Reloc::Static,
        },
        None,
    );

    let MachineSource::Build { cpu, opt, reloc } = object.machine else {
        panic!("a build request must stay a build request");
    };
    assert_eq!(cpu, TargetCpu::Native);
    assert_eq!(opt, OptLevel::Aggressive);
    assert_eq!(reloc, Reloc::Static);
}

/// A shared machine is handed through by reference: copying it is
/// impossible, and rebuilding one would pay the construction twice.
#[test]
fn test_object_hands_the_shared_machine_through_by_reference() {
    let shared = host_machine();

    let object = ObjectEmit::object(MachineSource::Shared(&shared), None);

    let MachineSource::Shared(held) = object.machine else {
        panic!("a shared machine must stay shared");
    };
    assert!(ptr::eq(held, &shared));
}

#[test]
fn test_object_keeps_the_profiler_it_was_given() {
    let prof = Profiler::new(None);

    let object = ObjectEmit::object(
        MachineSource::Build {
            cpu: TargetCpu::Generic,
            opt: OptLevel::None,
            reloc: Reloc::Pic,
        },
        Some(&prof),
    );

    assert!(object.prof.is_some_and(|held| ptr::eq(held, &prof)));
}

#[test]
fn test_object_without_a_profiler_has_none() {
    let object = ObjectEmit::object(
        MachineSource::Build {
            cpu: TargetCpu::Generic,
            opt: OptLevel::None,
            reloc: Reloc::Pic,
        },
        None,
    );

    assert!(object.prof.is_none());
}

/// The plan is `Copy` so one value feeds every entry point, and the copy
/// must carry the same relocation model the object was emitted with.
#[test]
fn test_plan_copy_carries_the_same_references_and_relocation_model() {
    let target = Target {
        os: Platform::Linux,
        arch: Arch::Aarch64,
    };
    let output = Path::new("out");
    let link = LinkConfig::default();
    let plan = BinaryEmitPlan {
        target: &target,
        output,
        link: &link,
        reloc: Reloc::Static,
        prof: None,
    };

    let copy = plan;

    assert!(ptr::eq(copy.target, plan.target));
    assert!(ptr::eq(copy.link, plan.link));
    assert_eq!(copy.output, plan.output);
    assert_eq!(copy.reloc, Reloc::Static);
    assert!(copy.prof.is_none());
}
