//! The entry points that compose object emission with the link: module (or IR
//! text) in, executable out.
//!
//! Entry invariant: a module whose triple is the caller's target. Exit
//! invariant: one executable at `plan.output`, and no scratch artefact left
//! behind on any path out.

use std::path::{Path, PathBuf};

use inkwell::context::Context;
use inkwell::memory_buffer::MemoryBuffer;
use inkwell::module::Module;
use inkwell::targets::TargetMachine;
use inkwell::OptimizationLevel;

use axle_codegen_kernel::machine;
use axle_common::timed;

use super::machine::write_module;
use super::plan::{BinaryEmitPlan, MachineSource, ObjectEmit, TargetCpu};
use super::scratch::{object_path, TempBuildDir};
use crate::binary::linker::{link_to_executable, LinkConfig};
use crate::error::msg;
use crate::error::{emit_err, CodegenError};
use crate::target::TargetSpec;
use crate::timings;

/// LLVM diagnostic label for the buffer wrapping an IR-text input in
/// [`ir_to_binary`].
const IR_TEXT_BUFFER_LABEL: &str = "module";

/// Emit a Module to a native executable via the LLVM toolchain.
///
/// Pipeline:
/// 1. Create a unique temp dir for intermediates.
/// 2. Emit the module to an object file (`.o` / `.obj`).
/// 3. Link with the Axle staticlibs into `output`.
/// 4. Clean up the temp dir.
///
/// `context` is unused but kept in the signature so callers keep the
/// LLVM context alive for the whole emit (dropping it early would
/// invalidate `module`).
pub fn module_to_binary(
    _context: &Context,
    module: &Module,
    target: &TargetSpec,
    output: &Path,
) -> Result<(), CodegenError> {
    module_to_binary_with_cpu(
        module,
        TargetCpu::Generic,
        OptimizationLevel::Default,
        &BinaryEmitPlan {
            target,
            output,
            link: &LinkConfig::default(),
            reloc: machine::DEFAULT_RELOC,
            prof: None,
        },
    )
}

/// Emit a Module to a native executable, choosing the target CPU and
/// optimisation level. Used by the compiler's binary path so `-O2` /
/// `-O3` builds get host-tuned codegen instead of the historical
/// default `OptimizationLevel::Default` / `TargetCpu::Generic` mix.
pub fn module_to_binary_with_cpu(
    module: &Module,
    cpu: TargetCpu,
    opt: OptimizationLevel,
    plan: &BinaryEmitPlan<'_>,
) -> Result<(), CodegenError> {
    crate::pin_module_layout(module, plan.target.triple());
    let emit = ObjectEmit::object(
        MachineSource::Build {
            cpu,
            opt,
            reloc: plan.reloc,
        },
        plan.prof,
    );
    emit_and_link(plan, |obj_file| write_module(module, obj_file, &emit))
}

/// Emit a Module to a native executable using a **pre-built**
/// `TargetMachine` — the one the pass pipeline already constructed, so
/// an `-O ≥ 1` compile pays `create_target_machine` once instead of
/// twice.
///
/// `reloc` on `plan` must match the model `machine` was built with:
/// `TargetMachine` exposes no getter for it, and the linker stage needs
/// it to decide `-no-pie`.
pub fn module_to_binary_with_machine(
    module: &Module,
    machine: &TargetMachine,
    plan: &BinaryEmitPlan<'_>,
) -> Result<(), CodegenError> {
    crate::pin_module_layout(module, plan.target.triple());
    let emit = ObjectEmit::object(MachineSource::Shared(machine), plan.prof);
    emit_and_link(plan, |obj_file| write_module(module, obj_file, &emit))
}

/// Parse a textual LLVM IR string and emit it as a native executable.
///
/// Kept around for callers that still hand IR strings instead of
/// building a `Module` directly (tests, replays).
pub fn ir_to_binary(ir: &str, target: &TargetSpec, output: &Path) -> Result<(), CodegenError> {
    let context = Context::create();
    let memory_buffer = MemoryBuffer::create_from_memory_range(ir.as_bytes(), IR_TEXT_BUFFER_LABEL);
    let module = context
        .create_module_from_ir(memory_buffer)
        .map_err(|e| emit_err(msg::parse_llvm_ir_failed(e)))?;
    module_to_binary(&context, &module, target, output)
}

/// The single-object case of [`objects_to_binary`]: emit one module into the
/// scratch dir, then link it.
///
/// The two stages are timed **apart** because they answer different
/// questions and are fixed by different work: [`timings::OBJ_EMIT`] is
/// LLVM's backend (instruction selection, register allocation, assembly
/// emission), which grows with the CFG the module hands it, while
/// [`timings::LINK`] is a linker subprocess whose cost is dominated by the
/// archives on its command line. Reported as one number they are
/// indistinguishable, and a fused reading is what let the shape of the cost
/// stay unattributed.
fn emit_and_link(
    plan: &BinaryEmitPlan<'_>,
    write_obj: impl FnOnce(&Path) -> Result<(), CodegenError>,
) -> Result<(), CodegenError> {
    objects_to_binary(plan, |scratch| {
        let obj_file = object_path(scratch, plan.target, 0);
        timed(plan.prof, timings::OBJ_EMIT, timings::EMIT_DEPTH, || {
            write_obj(&obj_file)
        })
        .map_err(|e| vec![e])?;
        Ok(vec![obj_file])
    })
    // This entry point emits one object, so at most one error can come back;
    // an empty vec is impossible but is not worth a panic to prove.
    .map_err(|errors| {
        errors
            .into_iter()
            .next()
            .unwrap_or_else(|| emit_err(msg::EMIT_FAILED_WITHOUT_DETAIL.to_string()))
    })
}

/// Set up the per-build scratch dir, run `write_objs` to fill it with one or
/// more object files, then link them all into `plan.output`.
///
/// The object files are handed to the linker **in the order returned**, ahead
/// of the Axle archives — `LinkInputs` documents why that tail order is
/// load-bearing, and this adds nothing to it: user objects have always come
/// first, and several of them still do.
///
/// The `TempBuildDir` `Drop` still cleans the scratch dir up on any `?`
/// short-circuit out of `write_objs` or the link step — so a worker that
/// failed leaves no half-written object anywhere a later build could find it.
pub fn objects_to_binary(
    plan: &BinaryEmitPlan<'_>,
    write_objs: impl FnOnce(&Path) -> Result<Vec<PathBuf>, Vec<CodegenError>>,
) -> Result<(), Vec<CodegenError>> {
    let scratch = TempBuildDir::new().map_err(|e| vec![e])?;
    let objects = write_objs(scratch.path())?;
    timed(plan.prof, timings::LINK, timings::EMIT_DEPTH, || {
        link_to_executable(
            plan.target,
            scratch.path(),
            &objects,
            plan.output,
            plan.reloc,
            plan.link,
        )
    })
    .map_err(|e| vec![e])
}

#[cfg(test)]
mod tests {
    use std::env;

    use super::*;
    use crate::target::{Arch, Platform};

    /// A failing emit must not reach the linker, and must leave the scratch
    /// directory gone: the objects a partial build wrote are exactly what a
    /// link over "whatever is there" would pick up.
    #[test]
    fn test_objects_to_binary_drops_the_scratch_dir_when_emission_fails() {
        let target = TargetSpec::new(Platform::Linux, Arch::X86_64);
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
}
