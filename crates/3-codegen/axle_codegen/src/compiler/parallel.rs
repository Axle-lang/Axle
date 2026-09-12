//! The split-binary half of
//! [`Compiler::compile_hir_to_binary`](crate::Compiler::compile_hir_to_binary):
//! what one codegen unit *is*, lowered into a context the kernel supplies.
//!
//! Entry invariant: a plan per unit ([`crate::units::plan`]) whose bodies
//! partition the program. Exit invariant: one object file per unit, in unit
//! order, every body defined exactly once across them.
//!
//! No LLVM mechanism lives here. The threads and the per-worker `Context` are
//! [`axle_codegen_kernel::machine::emit_units`]; the module → object write is
//! `binary::write_module`, the same door every other emit path takes. What is
//! left is the Axle half: which plan a worker builds, and what a split build
//! reports.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use axle_common::Profiler;
use axle_hir::HirProgram;

use axle_codegen_kernel::ir::Context;
use axle_codegen_kernel::machine::UnitEmitError;

use super::Compiler;
use crate::binary::{write_module, MachineSource, ObjectEmit, TargetCpu};
use crate::ensure_targets_for_triple;
use crate::error::{internal_err, llvm_err_vec, msg, CodegenError};
use crate::timings::{self, EMIT_DEPTH, IR_BUILD, LLVM_OPT, OBJ_EMIT};
use crate::units::UnitPlan;

/// What one unit spent, so a split build reports the stages a single-module
/// build reports.
#[derive(Debug, Default, Clone, Copy)]
struct UnitTimings {
    ir_build: Duration,
    llvm_opt: Duration,
    obj_emit: Duration,
}

impl UnitTimings {
    /// The per-stage maximum across units — the wall clock of a stage every
    /// unit runs at once. A sum would report CPU time and read as a regression
    /// against the serial build the row exists to be compared with.
    fn max(self, other: Self) -> Self {
        Self {
            ir_build: self.ir_build.max(other.ir_build),
            llvm_opt: self.llvm_opt.max(other.llvm_opt),
            obj_emit: self.obj_emit.max(other.obj_emit),
        }
    }
}

/// Lower, optimise and emit one object per plan, concurrently, into the paths
/// `outputs` names.
pub(super) fn emit_units(
    compiler: &Compiler,
    hir: &HirProgram,
    plans: &[UnitPlan],
    outputs: &[PathBuf],
    prof: Option<&Profiler>,
) -> Result<(), Vec<CodegenError>> {
    // Registering LLVM's backends mutates a process-global registry. It is
    // `Once`-guarded; doing it here keeps that guard uncontended.
    ensure_targets_for_triple(compiler.effective_target().triple());

    let timings = axle_codegen_kernel::machine::emit_units(outputs, |context, index, object| {
        let plan = plans
            .get(index)
            .ok_or_else(|| vec![internal_err(msg::CODEGEN_UNIT_PLAN_MISSING)])?;
        emit_one_unit(compiler, hir, plan, context, object)
    })
    .map_err(flatten_unit_errors)?;

    record_stage_maxima(
        prof,
        timings
            .into_iter()
            .fold(UnitTimings::default(), UnitTimings::max),
    );
    Ok(())
}

/// Build one unit's module end to end and write its object file. Everything
/// LLVM owns for this unit lives and dies inside the worker's `context`.
fn emit_one_unit(
    compiler: &Compiler,
    hir: &HirProgram,
    plan: &UnitPlan,
    context: &Context,
    object: &Path,
) -> Result<UnitTimings, Vec<CodegenError>> {
    let mut timings = UnitTimings::default();

    let started = Instant::now();
    let module = compiler.prepare_user_module(hir, context, plan)?;
    timings.ir_build = started.elapsed();

    let machine = compiler.pass_target_machine()?;
    let started = Instant::now();
    compiler.run_passes(&module, machine.as_ref())?;
    timings.llvm_opt = started.elapsed();

    let started = Instant::now();
    let emit = ObjectEmit::object(
        match &machine {
            Some(m) => MachineSource::Shared(m),
            // `-O0` built no host-tuned machine, so the object goes out through
            // the generic-CPU path — the reproducible shape a single-module
            // `-O0` build takes.
            None => MachineSource::Build {
                cpu: TargetCpu::Generic,
                opt: compiler.opt_level.to_machine(),
                reloc: compiler.reloc_mode(),
            },
        },
        // The workers run at once and `Profiler` collects through interior
        // mutability, so no unit may hold it. The maxima below are how a split
        // build reports instead.
        None,
    );
    write_module(&module, object, &emit).map_err(|e| vec![e])?;
    timings.obj_emit = started.elapsed();
    Ok(timings)
}

/// Flatten the kernel's per-unit failures into one diagnostic list, naming the
/// unit for a worker that unwound and so carries no error of its own.
fn flatten_unit_errors(errors: Vec<UnitEmitError<Vec<CodegenError>>>) -> Vec<CodegenError> {
    errors
        .into_iter()
        .flat_map(|e| match e {
            UnitEmitError::Unit(unit_errors) => unit_errors,
            UnitEmitError::Panicked { index, detail } => {
                llvm_err_vec(msg::codegen_unit_worker_panicked(index, detail.as_deref()))
            }
        })
        .collect()
}

/// Report a split build's stages under the names a single-module build uses, so
/// the two are read off one column.
///
/// Filed one level below `emit+link`, beside `link`: in a split build every one
/// of these stages runs inside that block, and a row at its parent's depth
/// reads as work done beside the parent rather than inside it.
fn record_stage_maxima(prof: Option<&Profiler>, worst: UnitTimings) {
    timings::record(prof, IR_BUILD, EMIT_DEPTH, worst.ir_build);
    timings::record(prof, LLVM_OPT, EMIT_DEPTH, worst.llvm_opt);
    timings::record(prof, OBJ_EMIT, EMIT_DEPTH, worst.obj_emit);
}
