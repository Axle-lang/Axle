//! How many codegen units a build asks for, and which bodies each owns.
//!
//! Entry: the HIR, and for the probe-based plan the whole-program module whose
//! surviving definitions say what the program reaches. Exit: the
//! [`UnitPlan`]s the emit path turns into modules; the allocation algorithm
//! itself lives in `axle_codegen_lowering::units`, this only decides the count
//! and which of the two plans to take.

use std::collections::HashSet;
use std::num::NonZeroUsize;
use std::thread;

use axle_codegen_lowering::units::{self, EmittedSet, UnitPlan};

use axle_codegen_llvm_kernel::ir::Function;
use axle_codegen_llvm_kernel::module::Module;

use super::Compiler;

impl Compiler {
    /// Whether this build can end up with more than one unit, decided from the
    /// HIR before any module exists.
    ///
    /// Only over-estimates: the weight covers every emittable body and the
    /// built module's reachability can only remove some. A `false` is final,
    /// which lets the whole-program module be timed under its real row from
    /// the start.
    pub(super) fn may_split(&self, hir: &axle_hir::program::HirProgram) -> bool {
        let all = EmittedSet::whole_program(hir);
        self.requested_unit_count(hir, &all) > 1
    }

    /// How many units the build asks for: the explicit `--codegen-units` when
    /// there is one, otherwise the count the emitted set's stamped weight and
    /// the machine's parallelism call for.
    pub(super) fn requested_unit_count(
        &self,
        hir: &axle_hir::program::HirProgram,
        emitted: &EmittedSet,
    ) -> usize {
        match self.codegen_units {
            Some(n) => n,
            None => units::unit_count_for(units::total_weight(hir, emitted), host_parallelism()),
        }
    }

    /// The units of a split build planned from the reachability sema stamped,
    /// or `None` when there is none to read or the program fits one unit.
    ///
    /// "None to read" is a program in which no function is stamped unreached:
    /// either sema dropped nothing, or it was not asked to. Both take the
    /// probe below, which is always right and costs one whole-program module.
    pub(super) fn units_from_stamped_reach(
        &self,
        hir: &axle_hir::program::HirProgram,
    ) -> Option<Vec<UnitPlan>> {
        if self.codegen_units == Some(1) {
            return None;
        }
        if !units::reach_is_stamped(hir) {
            return None;
        }
        let emitted = EmittedSet::whole_program(hir);
        let requested = self.requested_unit_count(hir, &emitted);
        let units = units::plan(hir, requested, &emitted);
        (units.len() > 1).then_some(units)
    }

    /// The codegen units this build emits, in unit order.
    ///
    /// An explicit `--codegen-units` wins; otherwise the count follows the
    /// program's stamped weight and the machine's parallelism
    /// ([`axle_codegen_lowering::units::unit_count_for`]), cross-compile included.
    pub(super) fn unit_plans(
        &self,
        hir: &axle_hir::program::HirProgram,
        probe: &Module<'_>,
    ) -> Vec<UnitPlan> {
        // The pin is answered without reading the probe.
        if self.codegen_units == Some(1) {
            return vec![UnitPlan::whole_program()];
        }
        let emitted = EmittedSet::from_defined_symbols(hir, &defined_symbols(probe));
        // `units::plan` holds the ceiling for both paths.
        let requested = self.requested_unit_count(hir, &emitted);
        units::plan(hir, requested, &emitted)
    }
}

/// How many units the machine can build at once; one when the platform will
/// not say, so such a build does not split into work it has no threads for.
fn host_parallelism() -> usize {
    thread::available_parallelism()
        .map(NonZeroUsize::get)
        .unwrap_or(1)
}

/// The LLVM symbol of every function `module` **defines**.
///
/// Read after internalisation and dead-stripping, so it is the set the program
/// reaches, which the HIR cannot say. A bodyless declaration is excluded; a
/// name that is not valid UTF-8 cannot match an Axle symbol and is dropped
/// rather than lossily converted.
pub(super) fn defined_symbols(module: &Module<'_>) -> HashSet<String> {
    module
        .functions()
        .filter(|f| f.block_count() > 0)
        .map(Function::name)
        .collect()
}
