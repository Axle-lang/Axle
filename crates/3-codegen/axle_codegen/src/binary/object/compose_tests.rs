//! Unit tests of the `compose` module.

use std::env;

use super::*;
use axle_common::target::{Arch, Platform};

/// A failing emit must not reach the linker, and must leave the scratch
/// directory gone: the objects a partial build wrote are exactly what a
/// link over "whatever is there" would pick up.
#[test]
fn test_objects_to_binary_drops_the_scratch_dir_when_emission_fails() {
    let target = Target {
        os: Platform::Linux,
        arch: Arch::X86_64,
    };
    let output = env::temp_dir().join("axle_never_linked");
    let plan = BinaryEmitPlan {
        target: &target,
        output: &output,
        link: &LinkConfig::default(),
        reloc: machine::DEFAULT_RELOC,
        prof: None,
    };
    let mut seen = PathBuf::new();
    let result = objects_to_binary(&plan, |scratch| {
        seen = scratch.to_path_buf();
        Err(vec![emit_err("emission refused".to_string())])
    });
    assert!(result.is_err(), "the failure must propagate");
    assert!(
        !seen.exists(),
        "the scratch dir must not survive the failure"
    );
    assert!(
        !output.exists(),
        "no executable may be produced when emission failed"
    );
}

use std::process;

use axle_common::Profiler;

use axle_codegen_llvm_kernel::calls::FnParams;

/// An LLVM IR text that is not IR.
const NOT_IR: &str = "this is not llvm ir";

fn linux() -> Target {
    Target {
        os: Platform::Linux,
        arch: Arch::X86_64,
    }
}

fn output_path(tag: &str) -> PathBuf {
    env::temp_dir().join(format!("axle_compose_{}_{}", process::id(), tag))
}

fn emit_message(err: CodegenError) -> String {
    let CodegenError::EmitError { message } = err else {
        panic!("expected an emit error");
    };
    message
}

/// A module with no triple whose only function's entry block has no
/// terminator: it assembles, and it does not verify.
fn unverifiable_unpinned_module(ctx: &Context) -> Module<'_> {
    let module = ctx.open_module("bad_compose");
    let fn_ty = FnParams::new().fn_type_void(ctx.types());
    let f = module.declare_function("f", fn_ty, None);
    let builder = ctx.open_builder();
    let ir = builder.ir();
    let _entry = ir.append_in(f, "entry");
    module
}

#[test]
fn test_ir_to_binary_text_that_is_not_ir_is_refused_before_any_emit() {
    let output = output_path("not_ir");

    let err = ir_to_binary(NOT_IR, &linux(), &output).expect_err("the text is not IR");

    let message = emit_message(err);
    assert!(
        message.starts_with(&msg::parse_llvm_ir_failed("")),
        "got: {message}"
    );
    assert!(!output.exists());
}

#[test]
fn test_module_to_binary_with_cpu_unverifiable_module_is_refused_without_an_executable() {
    let ctx = Context::new();
    let module = unverifiable_unpinned_module(&ctx);
    let target = linux();
    let output = output_path("with_cpu_unverifiable");
    let link = LinkConfig::default();
    let plan = BinaryEmitPlan {
        target: &target,
        output: &output,
        link: &link,
        reloc: machine::DEFAULT_RELOC,
        prof: None,
    };

    let err = module_to_binary_with_cpu(&module, TargetCpu::Generic, OptLevel::None, &plan)
        .expect_err("the module does not verify");

    let message = emit_message(err);
    assert!(
        message.starts_with(&msg::module_verify_failed("")),
        "got: {message}"
    );
    assert!(!output.exists());
}

/// The module is pinned to the plan's target before the machine is built:
/// a cross-compile must not be emitted for whatever triple the module
/// happened to carry.
#[test]
fn test_module_to_binary_with_cpu_pins_the_module_to_the_plan_target() {
    let ctx = Context::new();
    let module = unverifiable_unpinned_module(&ctx);
    let target = linux();
    let output = output_path("with_cpu_pin");
    let link = LinkConfig::default();
    let plan = BinaryEmitPlan {
        target: &target,
        output: &output,
        link: &link,
        reloc: machine::DEFAULT_RELOC,
        prof: None,
    };

    module_to_binary_with_cpu(&module, TargetCpu::Generic, OptLevel::None, &plan)
        .expect_err("the module does not verify");

    assert_eq!(module.triple(), target.triple());
}

#[test]
fn test_module_to_binary_with_machine_unverifiable_module_is_refused() {
    let ctx = Context::new();
    let module = unverifiable_unpinned_module(&ctx);
    let target = linux();
    let shared = machine::build_machine(
        target.triple(),
        "generic",
        "",
        OptLevel::None,
        machine::Reloc::Pic,
    )
    .expect("a machine for the linux triple must build");
    let output = output_path("with_machine_unverifiable");
    let link = LinkConfig::default();
    let plan = BinaryEmitPlan {
        target: &target,
        output: &output,
        link: &link,
        reloc: machine::Reloc::Pic,
        prof: None,
    };

    let err = module_to_binary_with_machine(&module, &shared, &plan)
        .expect_err("the module does not verify");

    let message = emit_message(err);
    assert!(
        message.starts_with(&msg::module_verify_failed("")),
        "got: {message}"
    );
    assert!(!output.exists());
}

#[test]
fn test_module_to_binary_with_machine_pins_the_module_to_the_plan_target() {
    let ctx = Context::new();
    let module = unverifiable_unpinned_module(&ctx);
    let target = linux();
    let shared = machine::build_machine(
        target.triple(),
        "generic",
        "",
        OptLevel::None,
        machine::Reloc::Pic,
    )
    .expect("a machine for the linux triple must build");
    let output = output_path("with_machine_pin");
    let link = LinkConfig::default();
    let plan = BinaryEmitPlan {
        target: &target,
        output: &output,
        link: &link,
        reloc: machine::Reloc::Pic,
        prof: None,
    };

    module_to_binary_with_machine(&module, &shared, &plan).expect_err("the module does not verify");

    assert_eq!(module.triple(), target.triple());
}

#[test]
fn test_module_to_binary_unverifiable_module_is_refused_without_an_executable() {
    let ctx = Context::new();
    let module = unverifiable_unpinned_module(&ctx);
    let output = output_path("default_unverifiable");

    let err =
        module_to_binary(&ctx, &module, &linux(), &output).expect_err("the module does not verify");

    let message = emit_message(err);
    assert!(
        message.starts_with(&msg::module_verify_failed("")),
        "got: {message}"
    );
    assert!(!output.exists());
}

/// An emit failure comes back as itself: the single-object entry point may
/// not replace it with the generic fallback text.
#[test]
fn test_emit_and_link_returns_the_emit_error_it_was_given() {
    let target = linux();
    let output = output_path("emit_error");
    let link = LinkConfig::default();
    let plan = BinaryEmitPlan {
        target: &target,
        output: &output,
        link: &link,
        reloc: machine::DEFAULT_RELOC,
        prof: None,
    };

    let err =
        emit_and_link(&plan, |_| Err(emit_err("backend refused"))).expect_err("the emit failed");

    assert_eq!(emit_message(err), "backend refused");
}

#[test]
fn test_emit_and_link_hands_a_unix_target_the_unit_zero_object_path() {
    let target = linux();
    let output = output_path("unix_object");
    let link = LinkConfig::default();
    let plan = BinaryEmitPlan {
        target: &target,
        output: &output,
        link: &link,
        reloc: machine::DEFAULT_RELOC,
        prof: None,
    };
    let mut handed = PathBuf::new();
    let mut scratch_existed = false;

    emit_and_link(&plan, |obj_file| {
        handed = obj_file.to_path_buf();
        scratch_existed = obj_file.parent().is_some_and(Path::is_dir);
        Err(emit_err("stop before the link"))
    })
    .expect_err("the closure refuses");

    assert!(handed.ends_with("module.o"), "got {handed:?}");
    assert!(scratch_existed, "the scratch dir must exist while emitting");
}

#[test]
fn test_emit_and_link_hands_a_windows_target_an_obj_path() {
    let target = Target {
        os: Platform::Windows,
        arch: Arch::X86_64,
    };
    let output = output_path("windows_object");
    let link = LinkConfig::default();
    let plan = BinaryEmitPlan {
        target: &target,
        output: &output,
        link: &link,
        reloc: machine::DEFAULT_RELOC,
        prof: None,
    };
    let mut handed = PathBuf::new();

    emit_and_link(&plan, |obj_file| {
        handed = obj_file.to_path_buf();
        Err(emit_err("stop before the link"))
    })
    .expect_err("the closure refuses");

    assert!(handed.ends_with("module.obj"), "got {handed:?}");
}

/// Only the emit stage ran: a failed emit must not file a link row for a
/// link that never started.
#[test]
fn test_emit_and_link_failed_emit_files_the_emit_row_and_no_link_row() {
    let target = linux();
    let output = output_path("rows");
    let link = LinkConfig::default();
    let prof = Profiler::new(None);
    let plan = BinaryEmitPlan {
        target: &target,
        output: &output,
        link: &link,
        reloc: machine::DEFAULT_RELOC,
        prof: Some(&prof),
    };

    emit_and_link(&plan, |_| Err(emit_err("backend refused"))).expect_err("the emit failed");

    let samples = prof.samples();
    let names: Vec<&str> = samples.iter().map(|sample| sample.name).collect();
    assert_eq!(names, vec![timings::OBJ_EMIT]);
    let depths: Vec<u8> = samples.iter().map(|sample| sample.depth).collect();
    assert_eq!(depths, vec![timings::EMIT_DEPTH]);
}

/// A worker pool may fail on several units at once; every refusal reaches
/// the caller, in the order the closure produced them.
#[test]
fn test_objects_to_binary_returns_every_emission_error_in_order() {
    let target = linux();
    let output = output_path("many_errors");
    let link = LinkConfig::default();
    let plan = BinaryEmitPlan {
        target: &target,
        output: &output,
        link: &link,
        reloc: machine::DEFAULT_RELOC,
        prof: None,
    };

    let errors = objects_to_binary(&plan, |_| {
        Err(vec![emit_err("first unit"), emit_err("second unit")])
    })
    .expect_err("both units failed");

    let messages: Vec<String> = errors.into_iter().map(emit_message).collect();
    assert_eq!(messages, vec!["first unit", "second unit"]);
}

#[test]
fn test_objects_to_binary_creates_the_scratch_dir_before_the_closure_runs() {
    let target = linux();
    let output = output_path("scratch_exists");
    let link = LinkConfig::default();
    let plan = BinaryEmitPlan {
        target: &target,
        output: &output,
        link: &link,
        reloc: machine::DEFAULT_RELOC,
        prof: None,
    };
    let mut existed_inside = false;

    objects_to_binary(&plan, |scratch| {
        existed_inside = scratch.is_dir();
        Err(vec![emit_err("stop before the link")])
    })
    .expect_err("the closure refuses");

    assert!(
        existed_inside,
        "the closure needs a directory to write into"
    );
}

#[test]
fn test_objects_to_binary_failed_emission_files_no_link_row() {
    let target = linux();
    let output = output_path("no_link_row");
    let link = LinkConfig::default();
    let prof = Profiler::new(None);
    let plan = BinaryEmitPlan {
        target: &target,
        output: &output,
        link: &link,
        reloc: machine::DEFAULT_RELOC,
        prof: Some(&prof),
    };

    objects_to_binary(&plan, |_| Err(vec![emit_err("backend refused")]))
        .expect_err("the emit failed");

    assert!(prof.samples().is_empty(), "no stage ran to completion");
}
