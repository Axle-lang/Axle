//! Unit tests of the `machine` module.

use std::path::PathBuf;
use std::{env, fs, process};

use axle_codegen_llvm_kernel::calls::FnParams;
use axle_codegen_llvm_kernel::ir::Context;
use axle_codegen_llvm_kernel::machine::{host_triple, EmitFormat, OptLevel};

use super::*;

/// A module whose only function's entry block has no terminator: it
/// assembles, and it does not verify.
fn unverifiable_module(ctx: &Context) -> Module<'_> {
    let module = ctx.open_module("bad_emit");
    machine::pin_to_triple(&module, host_triple());
    let fn_ty = FnParams::new().fn_type_void(ctx.types());
    let f = module.declare_function("f", fn_ty, None);
    let builder = ctx.open_builder();
    let ir = builder.ir();
    let _entry = ir.append_in(f, "entry");
    module
}

fn scratch(tag: &str) -> PathBuf {
    env::temp_dir().join(format!("axle_bad_emit_{}_{}.o", process::id(), tag))
}

/// `TargetCpu::Native` must hand LLVM a real host CPU name,
/// not the empty string. Some hosts return
/// "generic" if features aren't initialised — but the name is
/// still set, so this guards against the *empty* failure mode
/// where `create_target_machine` silently falls back.
#[test]
fn test_host_cpu_resolves_to_a_non_empty_name() {
    let (name, _features) = machine::host_cpu();
    assert!(!name.is_empty(), "host CPU name must be non-empty");
}

/// The emit choke point must verify: an unverifiable module must surface a
/// typed error and leave no object on disk, instead of handing invalid IR
/// to the backend. Guards the `ir_to_binary` / bare `--emit` paths, which
/// skip the pre-pass verify.
#[test]
fn test_write_module_rejects_an_unverifiable_module() {
    let ctx = Context::new();
    let module = unverifiable_module(&ctx);

    let out = scratch("build");
    let _ = fs::remove_file(&out);
    let result = write_module(
        &module,
        &out,
        &ObjectEmit::object(
            MachineSource::Build {
                cpu: TargetCpu::Generic,
                opt: OptLevel::None,
                reloc: Reloc::Pic,
            },
            None,
        ),
    );
    let written = out.exists();
    let _ = fs::remove_file(&out);
    assert!(
        result.is_err(),
        "an unverifiable module must not be written to disk"
    );
    assert!(
        !written,
        "no object file may be produced for an invalid module"
    );
}

/// …and the **shared-machine** shape must refuse it too.
///
/// That is the path a split build's workers take at `-O ≥ 2`, where the
/// pass pipeline's machine is reused. Emitting through it without
/// verifying writes a broken object that the linker accepts, so the first
/// sign is the built program misbehaving. The two shapes reach LLVM
/// through one door precisely so this cannot hold for one and not the
/// other.
#[test]
fn test_write_module_rejects_an_unverifiable_module_through_a_shared_machine() {
    let ctx = Context::new();
    let module = unverifiable_module(&ctx);
    let machine = machine::build_machine(
        host_triple(),
        machine::GENERIC_CPU,
        "",
        OptLevel::None,
        Reloc::Pic,
    )
    .expect("a machine for the host triple must build");

    let out = scratch("shared");
    let _ = fs::remove_file(&out);
    let result = write_module(
        &module,
        &out,
        &ObjectEmit {
            file_type: EmitFormat::Object,
            machine: MachineSource::Shared(&machine),
            prof: None,
        },
    );
    let written = out.exists();
    let _ = fs::remove_file(&out);
    assert!(
        result.is_err(),
        "a shared machine must not emit an unverifiable module either"
    );
    assert!(
        !written,
        "no object file may be produced for an invalid module"
    );
}

use axle_common::Profiler;

/// The one function of [`valid_module`].
const PROBE_FUNCTION: &str = "axle_probe_function";

/// A triple LLVM has no target for.
const UNKNOWN_TRIPLE: &str = "bogus-unknown-unknown";

/// A module that verifies and assembles: one function returning void.
fn valid_module(ctx: &Context) -> Module<'_> {
    let text = format!("define void @{PROBE_FUNCTION}() {{\n  ret void\n}}\n");
    let module = ctx
        .parse_ir(text.as_bytes(), "valid_emit")
        .expect("hand-written IR parses");
    machine::pin_to_triple(&module, host_triple());
    module
}

fn build_source(cpu: TargetCpu) -> MachineSource<'static> {
    MachineSource::Build {
        cpu,
        opt: OptLevel::None,
        reloc: Reloc::Pic,
    }
}

fn emit_message(err: CodegenError) -> String {
    let CodegenError::EmitError { message } = err else {
        panic!("expected an emit error");
    };
    message
}

fn sample_names(prof: &Profiler) -> Vec<&'static str> {
    prof.samples().iter().map(|sample| sample.name).collect()
}

#[test]
fn test_generic_cpu_is_the_name_llvm_reads_as_baseline() {
    assert_eq!(machine::GENERIC_CPU, "generic");
}

#[test]
fn test_backend_error_invalid_module_becomes_the_verification_message() {
    let err = backend_error(BackendError::InvalidModule("bad block".to_string()));

    assert_eq!(emit_message(err), msg::module_verify_failed("bad block"));
}

#[test]
fn test_backend_error_write_failure_becomes_the_object_emission_message() {
    let err = backend_error(BackendError::WriteFailed("disk full".to_string()));

    assert_eq!(emit_message(err), msg::emit_object_failed("disk full"));
}

#[test]
fn test_machine_error_unknown_triple_keeps_llvm_detail_in_the_lookup_message() {
    let err = machine_error(TargetMachineError::UnknownTriple("no backend".to_string()));

    assert_eq!(emit_message(err), msg::target_lookup_failed("no backend"));
}

#[test]
fn test_machine_error_unavailable_machine_gets_the_creation_message() {
    let err = machine_error(TargetMachineError::MachineUnavailable);

    assert_eq!(emit_message(err), msg::target_machine_create_failed());
}

#[test]
fn test_write_module_object_for_a_valid_module_is_written_and_not_empty() {
    let ctx = Context::new();
    let module = valid_module(&ctx);
    let out = scratch("valid_object");
    let _ = fs::remove_file(&out);

    let result = write_module(
        &module,
        &out,
        &ObjectEmit::object(build_source(TargetCpu::Generic), None),
    );

    let size = fs::metadata(&out).map(|meta| meta.len()).unwrap_or(0);
    let _ = fs::remove_file(&out);
    result.expect("a verified module must be emitted");
    assert!(size > 0, "the object file must hold code");
}

#[test]
fn test_write_module_assembly_format_writes_text_naming_the_function() {
    let ctx = Context::new();
    let module = valid_module(&ctx);
    let out = scratch("valid_assembly");
    let _ = fs::remove_file(&out);
    let emit = ObjectEmit {
        file_type: EmitFormat::Assembly,
        machine: build_source(TargetCpu::Generic),
        prof: None,
    };

    let result = write_module(&module, &out, &emit);

    let text = fs::read_to_string(&out).unwrap_or_default();
    let _ = fs::remove_file(&out);
    result.expect("a verified module must be emitted");
    assert!(text.contains(PROBE_FUNCTION), "assembly was: {text}");
}

#[test]
fn test_write_module_native_cpu_builds_a_machine_for_the_host() {
    let ctx = Context::new();
    let module = valid_module(&ctx);
    let out = scratch("native_cpu");
    let _ = fs::remove_file(&out);

    let result = write_module(
        &module,
        &out,
        &ObjectEmit::object(build_source(TargetCpu::Native), None),
    );

    let written = out.exists();
    let _ = fs::remove_file(&out);
    result.expect("the host CPU is valid for the host triple");
    assert!(written);
}

#[test]
fn test_write_module_unknown_triple_reports_the_target_lookup_failure() {
    let ctx = Context::new();
    let module = ctx.open_module("unknown_triple");
    machine::pin_to_triple(&module, UNKNOWN_TRIPLE);
    let out = scratch("unknown_triple");
    let _ = fs::remove_file(&out);

    let result = write_module(
        &module,
        &out,
        &ObjectEmit::object(build_source(TargetCpu::Generic), None),
    );

    let written = out.exists();
    let _ = fs::remove_file(&out);
    let message = emit_message(result.expect_err("no target exists for the triple"));
    assert!(
        message.starts_with(&msg::target_lookup_failed("")),
        "got: {message}"
    );
    assert!(!written);
}

#[test]
fn test_write_module_unverifiable_module_reports_the_verification_failure() {
    let ctx = Context::new();
    let module = unverifiable_module(&ctx);
    let out = scratch("verify_message");

    let result = write_module(
        &module,
        &out,
        &ObjectEmit::object(build_source(TargetCpu::Generic), None),
    );

    let message = emit_message(result.expect_err("the module does not verify"));
    assert!(
        message.starts_with(&msg::module_verify_failed("")),
        "got: {message}"
    );
}

#[test]
fn test_write_module_unwritable_destination_reports_the_object_emission_failure() {
    let ctx = Context::new();
    let module = valid_module(&ctx);
    let missing_dir = env::temp_dir().join(format!("axle_absent_emit_dir_{}", process::id()));
    let out = missing_dir.join("module.o");

    let result = write_module(
        &module,
        &out,
        &ObjectEmit::object(build_source(TargetCpu::Generic), None),
    );

    let message = emit_message(result.expect_err("the directory does not exist"));
    assert!(
        message.starts_with(&msg::emit_object_failed("")),
        "got: {message}"
    );
}

/// A built machine is a timed stage of its own; the three rows keep the
/// fixed cost of building from reading as a slower backend.
#[test]
fn test_write_module_build_source_records_machine_verify_and_backend_rows() {
    let ctx = Context::new();
    let module = valid_module(&ctx);
    let out = scratch("rows_build");
    let prof = Profiler::new(None);

    let result = write_module(
        &module,
        &out,
        &ObjectEmit::object(build_source(TargetCpu::Generic), Some(&prof)),
    );

    let _ = fs::remove_file(&out);
    result.expect("a verified module must be emitted");
    assert_eq!(
        sample_names(&prof),
        vec![timings::MACHINE, timings::VERIFY, timings::BACKEND]
    );
}

/// A shared machine was built by the caller, so no machine row may be
/// filed for it.
#[test]
fn test_write_module_shared_source_records_no_machine_row() {
    let ctx = Context::new();
    let module = valid_module(&ctx);
    let shared = machine::build_machine(
        host_triple(),
        machine::GENERIC_CPU,
        "",
        OptLevel::None,
        Reloc::Pic,
    )
    .expect("a machine for the host triple must build");
    let out = scratch("rows_shared");
    let prof = Profiler::new(None);

    let result = write_module(
        &module,
        &out,
        &ObjectEmit::object(MachineSource::Shared(&shared), Some(&prof)),
    );

    let _ = fs::remove_file(&out);
    result.expect("a verified module must be emitted");
    assert_eq!(sample_names(&prof), vec![timings::VERIFY, timings::BACKEND]);
}

#[test]
fn test_write_module_files_verify_and_backend_at_the_backend_depth() {
    let ctx = Context::new();
    let module = valid_module(&ctx);
    let out = scratch("rows_depth");
    let prof = Profiler::new(None);

    let result = write_module(
        &module,
        &out,
        &ObjectEmit::object(build_source(TargetCpu::Generic), Some(&prof)),
    );

    let _ = fs::remove_file(&out);
    result.expect("a verified module must be emitted");
    let depths: Vec<u8> = prof.samples().iter().map(|sample| sample.depth).collect();
    assert!(!depths.is_empty(), "the emit filed no row at all");
    assert!(
        depths.iter().all(|depth| *depth == timings::BACKEND_DEPTH),
        "got {depths:?}"
    );
}

/// A refused module reaches neither the verify nor the backend row: the
/// report would claim backend work that never ran.
#[test]
fn test_write_module_refused_module_files_no_row_through_a_shared_machine() {
    let ctx = Context::new();
    let module = unverifiable_module(&ctx);
    let shared = machine::build_machine(
        host_triple(),
        machine::GENERIC_CPU,
        "",
        OptLevel::None,
        Reloc::Pic,
    )
    .expect("a machine for the host triple must build");
    let out = scratch("rows_refused");
    let prof = Profiler::new(None);

    let result = write_module(
        &module,
        &out,
        &ObjectEmit::object(MachineSource::Shared(&shared), Some(&prof)),
    );

    result.expect_err("the module does not verify");
    assert!(sample_names(&prof).is_empty());
}
