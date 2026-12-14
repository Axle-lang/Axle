//! One module → one native file.
//!
//! The crate's single door onto LLVM's backend: every emit path — the linked
//! binary, `--emit=object`, `--emit=asm`, and each worker of a split build —
//! goes through [`write_module`], and the kernel's
//! [`machine::verify_and_write`] is what it reaches LLVM with.
//!
//! That door verifies, so no emit path can write an object from a module nobody
//! checked; a path that reached `Machine::write_to_file` on its own would be
//! exactly that path `axle_internal_lint`'s `object-emit-outside-door` rule.

use std::path::Path;

use axle_codegen_lowering::error::{emit_err, CodegenError};

use axle_codegen_llvm_kernel::machine::{
    self, BackendError, Machine, OptLevel, Reloc, TargetMachineError,
};
use axle_codegen_llvm_kernel::module::Module;

use super::plan::{MachineSource, ObjectEmit, TargetCpu};
use crate::error::msg;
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
    opt: OptLevel,
    reloc: Reloc,
    emit: &ObjectEmit<'_>,
) -> Result<Machine, CodegenError> {
    let triple = module.triple();

    // When the caller asks for the host CPU, surface its name + feature string
    // to LLVM so tight loops light up AVX2 / SSE4 / etc. `Generic` keeps the
    // safe default for reproducible outputs (CI, stdlib bitcode, …).
    let (cpu_name, cpu_features) = match cpu {
        TargetCpu::Generic => (GENERIC_CPU.to_string(), String::new()),
        TargetCpu::Native => machine::host_cpu(),
    };
    axle_common::timed(emit.prof, timings::MACHINE, timings::BACKEND_DEPTH, || {
        machine::build_machine(&triple, &cpu_name, &cpu_features, opt, reloc).map_err(machine_error)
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
        TargetMachineError::InvalidCpuName { name, fault } => {
            emit_err(msg::invalid_target_cpu(&name, fault))
        }
    }
}

#[cfg(test)]
#[path = "machine_tests.rs"]
mod tests;
