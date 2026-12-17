//! The split-binary half of
//! [`Compiler::compile_hir_to_binary`](crate::compiler::Compiler::compile_hir_to_binary):
//! what one codegen unit *is*, lowered into a context the kernel supplies.
//!
//! Entry invariant: a plan per unit ([`axle_codegen_lowering::units::plan`]) whose bodies
//! partition the program. Exit invariant: one object file per unit, in unit
//! order, every body defined exactly once across them.
//!
//! No LLVM mechanism lives here. The threads and the per-worker [`Context`] are
//! [`axle_codegen_llvm_kernel::machine::emit_units`]; the module → object write is
//! [`binary::write_module`](write_module), the same door every other emit path
//! takes.
//!
//! What is left is the Axle half: which plan a worker builds, and what a split
//! build reports.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use axle_common::Profiler;

use axle_hir::program::HirProgram;

use axle_codegen_llvm_kernel::ir::Context;
use axle_codegen_llvm_kernel::machine::{self, UnitEmitError};
use axle_codegen_lowering::error::{internal_err, llvm_err_vec, CodegenError};
use axle_codegen_lowering::units::UnitPlan;

use super::Compiler;
use crate::binary::{write_module, ObjectEmit};
use crate::error::msg;
use crate::timings::{self, EMIT_DEPTH, IR_BUILD, LLVM_OPT, OBJ_EMIT};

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
    // Before the fan-out: the target is one fact of the build, so its refusal
    // is one diagnostic and no worker builds a machine to repeat it.
    compiler.admit_target()?;

    // Registering LLVM's backends mutates a process-global registry. It is
    // `Once`-guarded; doing it here keeps that guard uncontended.
    machine::ensure_backends_for(compiler.effective_target().triple());

    let timings = machine::emit_units(outputs, |context, index, object| {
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
    let module = compiler.prepare_admitted_module(hir, context, plan)?;
    timings.ir_build = started.elapsed();

    let machine = compiler.pass_target_machine()?;
    let started = Instant::now();
    compiler.run_passes(&module, &machine)?;
    timings.llvm_opt = started.elapsed();

    let started = Instant::now();
    let emit = ObjectEmit::object(
        compiler.object_machine(&machine),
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
        .flat_map(|error| match error {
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

#[cfg(test)]
mod tests {
    use axle_codegen_lowering::error::llvm_err;

    use super::*;

    fn millis(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    /// A stage's wall clock is the slowest unit's, since the units run at once;
    /// a sum would be CPU time and read as a regression against the serial build.
    /// Each stage is maximised on its own, so the three answers come from
    /// different units.
    #[test]
    fn test_unit_timings_max_takes_the_slowest_unit_per_stage() {
        let fast_ir = UnitTimings {
            ir_build: millis(3),
            llvm_opt: millis(1),
            obj_emit: millis(9),
        };
        let slow_ir = UnitTimings {
            ir_build: millis(2),
            llvm_opt: millis(4),
            obj_emit: millis(5),
        };
        let worst = fast_ir.max(slow_ir);
        assert_eq!(worst.ir_build, millis(3));
        assert_eq!(worst.llvm_opt, millis(4));
        assert_eq!(worst.obj_emit, millis(9));
    }

    /// The fold starts from the default, so a single unit's timings come through
    /// unchanged; a fold that started from anything else would bias every row.
    #[test]
    fn test_unit_timings_default_is_the_identity_of_max() {
        let one = UnitTimings {
            ir_build: millis(7),
            llvm_opt: millis(0),
            obj_emit: millis(2),
        };
        let folded = one.max(UnitTimings::default());
        assert_eq!(folded.ir_build, millis(7));
        assert_eq!(folded.llvm_opt, millis(0));
        assert_eq!(folded.obj_emit, millis(2));
    }

    /// A feature the target does not define is one fact of the build, so a split
    /// build reports it once however many units it fans out to; checked per
    /// worker it would be one copy per unit, and each would build a machine to
    /// say it.
    #[test]
    fn test_emit_units_reports_a_refused_target_once_for_all_units() {
        const UNITS: usize = 3;
        let compiler =
            Compiler::new("units").with_target_cpu_attrs(None, Some("+avx512".to_string()));
        let plans: Vec<UnitPlan> = (0..UNITS).map(|_| UnitPlan::whole_program()).collect();
        let outputs: Vec<PathBuf> = (0..UNITS)
            .map(|unit| std::env::temp_dir().join(format!("axle_units_refused_{unit}.o")))
            .collect();

        let refused = emit_units(&compiler, &HirProgram::default(), &plans, &outputs, None)
            .expect_err("the target has no `avx512` feature");

        assert_eq!(refused.len(), 1, "{refused:?}");
    }

    /// Every unit's own error reaches the caller in unit order, so the diagnostic
    /// reads the same whichever worker finished first.
    #[test]
    fn test_flatten_unit_errors_keeps_each_unit_error_in_order() {
        let errors = vec![
            UnitEmitError::Unit(vec![llvm_err("first")]),
            UnitEmitError::Unit(vec![llvm_err("second"), llvm_err("third")]),
        ];
        let flat: Vec<String> = flatten_unit_errors(errors)
            .iter()
            .map(|e| e.to_string())
            .collect();
        assert_eq!(
            flat,
            vec![
                "LLVM error: first".to_string(),
                "LLVM error: second".to_string(),
                "LLVM error: third".to_string(),
            ]
        );
    }

    /// A worker that unwound carries no error of its own, so the diagnostic must
    /// name the unit by its index; without it the build reports a missing object
    /// with nothing to say which one.
    #[test]
    fn test_flatten_unit_errors_names_the_unit_of_a_worker_that_unwound() {
        let errors: Vec<UnitEmitError<Vec<CodegenError>>> = vec![UnitEmitError::Panicked {
            index: 3,
            detail: None,
        }];
        let flat = flatten_unit_errors(errors);
        assert_eq!(flat.len(), 1);
        let text = flat[0].to_string();
        assert!(text.contains("codegen unit 3"), "got: {text}");
    }

    /// A panic that carried its message keeps it, since a compiler assertion
    /// names its invariant there and dropping the message would leave only a
    /// unit number.
    #[test]
    fn test_flatten_unit_errors_carries_the_panic_detail() {
        let errors: Vec<UnitEmitError<Vec<CodegenError>>> = vec![UnitEmitError::Panicked {
            index: 1,
            detail: Some("slot table drifted".to_string()),
        }];
        let flat = flatten_unit_errors(errors);
        assert_eq!(flat.len(), 1);
        let text = flat[0].to_string();
        assert!(text.contains("codegen unit 1"), "got: {text}");
        assert!(text.contains("slot table drifted"), "got: {text}");
    }
}
