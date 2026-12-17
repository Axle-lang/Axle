//! The program-wide float contract that keeps every CPU level answering the same
//! bits.
//!
//! Entry: a program that has CPU-level copies on a build with no FMA unit of its
//! own. Exit: no function licenses a fusion to one rounding, and one
//! program-level journal line says that it was taken and names the first function
//! the `x86-64-v3` level enters.

use axle_hir_core::ids::FunctionId;
use axle_hir_core::stamp::Reason;
use axle_hir_core::verdict::FpMode;

use axle_hir::program::HirProgram;

use axle_sema_decisions::{record, Decision, Outcome, Subject};

use super::journal::CopyLevel;
use super::PASS_LABEL;

/// Whether an `a * b + c` may be fused into one rounding.
///
/// The default [`FpMode::Contract`] licenses it, and an FMA unit takes the
/// licence: a build compiled without one rounds twice, its `x86-64-v3` copy
/// once. The licence is not the copy's alone, because a callee the copy inlines
/// keeps its own mode, so the whole program gives it up: a build that cannot
/// fuse loses nothing, and every level answers the same bits. An explicit `fma`
/// is exact at every level and `@float(fast)` has accepted a host-dependent
/// answer, so neither is touched.
pub(super) struct Contraction;

impl Contraction {
    /// Hold every function of `program` that licenses a fusion to one rounding
    /// per operation, and file the step under the first function the `x86-64-v3`
    /// level entered.
    ///
    /// The step changes functions that have no copy, so the line is filed
    /// against the program and not against a function.
    pub(super) fn forbid_in(program: &mut HirProgram, first_entry: FunctionId) {
        let entry_name = program
            .try_function(first_entry)
            .map_or("", |function| function.name.as_str());
        record(|| {
            Decision {
            pass: PASS_LABEL,
            function: None,
            node: None,
            subject: Subject::FloatContraction,
            outcome: Outcome::Applied(Reason::FusionForbiddenForTheCopies),
            detail: format!(
                "every function rounds each multiply and add once, so the {} copy of `{entry_name}` answers the bits of the build, which has no fused multiply-add of its own",
                CopyLevel::V3.label(),
            ),
        }
        });
        for function in &mut program.functions {
            function.fp_mode = match function.fp_mode {
                FpMode::Contract | FpMode::Strict => FpMode::Strict,
                FpMode::Fast => FpMode::Fast,
            };
        }
    }
}
