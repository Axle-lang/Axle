//! One module → one native file.
//!
//! The crate's single door onto LLVM's backend: every emit path — the linked
//! binary, `--emit=object`, `--emit=asm`, and each worker of a split build —
//! goes through [`write_module`], and the kernel's
//! [`machine::verify_and_write`](axle_codegen_kernel::machine::verify_and_write) is what it
//! reaches inkwell with. That door verifies, so no emit path can write an
//! object from a module nobody checked; a path that reached
//! `TargetMachine::write_to_file` on its own would be exactly that path
//! (`tools/watchdogs/check_object_emit_is_confined.sh`).

use std::path::Path;

use inkwell::module::Module;
use inkwell::targets::TargetMachine;

use axle_codegen_kernel::machine;
use axle_codegen_kernel::machine::{BackendError, Reloc, TargetMachineError};

use super::plan::{MachineSource, ObjectEmit, TargetCpu};
use crate::error::{emit_err, msg, CodegenError};
use crate::timings;

/// CPU name handed to LLVM for a reproducible, host-independent object.
const GENERIC_CPU: &str = "generic";

/// Lower `module` to an object file (`.o` / `.obj`) or a native assembly file
/// (`.s`), through the machine `emit` names.
///
/// The module carries its own triple, so a cross-compile needs nothing extra
/// here: a machine built for this call is built for that triple, and a shared
/// one was built for it by the caller.
pub(crate) fn write_module(
    module: &Module<'_>,
    output: &Path,
    emit: &ObjectEmit<'_>,
) -> Result<(), CodegenError> {
    let built;
    let machine = match &emit.machine {
        MachineSource::Shared(m) => *m,
        MachineSource::Build { cpu, opt, reloc } => {
            built = build_for_module(module, *cpu, *opt, *reloc, emit)?;
            &built
        }
    };

    let spent = machine::verify_and_write(machine, module, emit.file_type, output)
        .map_err(backend_error)?;
    timings::record(
        emit.prof,
        timings::VERIFY,
        timings::BACKEND_DEPTH,
        spent.verify,
    );
    timings::record(
        emit.prof,
        timings::BACKEND,
        timings::BACKEND_DEPTH,
        spent.write,
    );
    Ok(())
}

/// Build a machine for the module's embedded triple.
///
/// Timed apart from the backend: scraping the host CPU name and feature string
/// is fixed cost the machine-sharing path avoids entirely, and fused into the
/// backend figure it reads as code generation getting slower.
fn build_for_module(
    module: &Module<'_>,
    cpu: TargetCpu,
    opt: inkwell::OptimizationLevel,
    reloc: Reloc,
    emit: &ObjectEmit<'_>,
) -> Result<TargetMachine, CodegenError> {
    let triple = module.get_triple();
    // Triple-aware init: native-only for the host (cheap), full init
    // for cross-compile (paid once per process). Avoids forcing every
    // host build to pay the heavyweight all-targets registration.
    crate::ensure_targets_for_triple(&triple.as_str().to_string_lossy());
    // When the caller asks for the host CPU, surface its name + feature string
    // to LLVM so tight loops light up AVX2 / SSE4 / etc. `Generic` keeps the
    // safe default for reproducible outputs (CI, stdlib bitcode, …).
    let (cpu_name, cpu_features): (String, String) = match cpu {
        TargetCpu::Generic => (GENERIC_CPU.to_string(), String::new()),
        TargetCpu::Native => (
            TargetMachine::get_host_cpu_name().to_string(),
            TargetMachine::get_host_cpu_features().to_string(),
        ),
    };
    axle_common::timed(emit.prof, timings::MACHINE, timings::BACKEND_DEPTH, || {
        machine::build_machine(
            &triple,
            &cpu_name,
            &cpu_features,
            opt,
            reloc,
            machine::DEFAULT_CODE_MODEL,
        )
        .map_err(machine_error)
    })
}

/// Map the kernel's backend refusal onto the emit diagnostics, keeping
/// "the module is invalid" and "the machine could not write it" apart.
fn backend_error(e: BackendError) -> CodegenError {
    match e {
        BackendError::InvalidModule(detail) => emit_err(msg::module_verify_failed(detail)),
        BackendError::WriteFailed(detail) => emit_err(msg::emit_object_failed(detail)),
    }
}

/// Map a kernel [`TargetMachineError`]
/// onto the object-emit diagnostic factories, preserving the distinct
/// "triple lookup failed" vs "machine creation failed" messages.
fn machine_error(e: TargetMachineError) -> CodegenError {
    match e {
        TargetMachineError::UnknownTriple(detail) => emit_err(msg::target_lookup_failed(detail)),
        TargetMachineError::MachineUnavailable => emit_err(msg::target_machine_create_failed()),
    }
}

#[cfg(test)]
mod tests {
    use axle_codegen_kernel::machine::EmitFormat;
    use std::env;
    use std::fs;
    use std::path::PathBuf;
    use std::process;

    use super::*;
    use inkwell::context::Context;
    use inkwell::OptimizationLevel;

    /// A module whose only function's entry block has no terminator: it
    /// assembles, and it does not verify.
    fn unverifiable_module(ctx: &Context) -> Module<'_> {
        let module = ctx.create_module("bad_emit");
        module.set_triple(&TargetMachine::get_default_triple());
        let fn_ty = ctx.void_type().fn_type(&[], false);
        let f = module.add_function("f", fn_ty, None);
        let _entry = ctx.append_basic_block(f, "entry");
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
        crate::ensure_llvm_targets_initialized();
        let name = TargetMachine::get_host_cpu_name().to_string();
        assert!(!name.is_empty(), "host CPU name must be non-empty");
    }

    /// The emit choke point must verify: an unverifiable module must surface a
    /// typed error and leave no object on disk, instead of handing invalid IR
    /// to the backend. Guards the `ir_to_binary` / bare `--emit` paths, which
    /// skip the pre-pass verify.
    #[test]
    fn test_write_module_rejects_an_unverifiable_module() {
        crate::ensure_llvm_targets_initialized();
        let ctx = Context::create();
        let module = unverifiable_module(&ctx);

        let out = scratch("build");
        let _ = fs::remove_file(&out);
        let result = write_module(
            &module,
            &out,
            &ObjectEmit::object(
                MachineSource::Build {
                    cpu: TargetCpu::Generic,
                    opt: OptimizationLevel::None,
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
    /// That is the path a split build's workers take at `-O ≥ 1`, where the
    /// pass pipeline's machine is reused. Emitting through it without
    /// verifying writes a broken object that the linker accepts, so the first
    /// sign is the built program misbehaving. The two shapes reach LLVM
    /// through one door precisely so this cannot hold for one and not the
    /// other.
    #[test]
    fn test_write_module_rejects_an_unverifiable_module_through_a_shared_machine() {
        crate::ensure_llvm_targets_initialized();
        let ctx = Context::create();
        let module = unverifiable_module(&ctx);
        let machine = machine::build_machine(
            &TargetMachine::get_default_triple(),
            GENERIC_CPU,
            "",
            OptimizationLevel::None,
            Reloc::Pic,
            machine::DEFAULT_CODE_MODEL,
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
}
