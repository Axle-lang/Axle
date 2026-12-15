//! The program-wide float contract that keeps every CPU level answering the same
//! bits.
//!
//! Entry: a program that has CPU-level copies on a build with no FMA unit of its
//! own. Exit: no function licenses a fusion to one rounding, and one
//! program-level journal line says that it was taken and for which copy.

use axle_hir_core::ids::FunctionId;
use axle_hir_core::stamp::Reason;
use axle_hir_core::verdict::FpMode;

use axle_hir::program::HirProgram;

use axle_sema_decisions::{record, Decision, Outcome, Subject};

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
    /// per operation, and file the step under the copy that required it.
    ///
    /// The step changes functions that have no copy, so the line is filed
    /// against the program and not against a function.
    pub(super) fn forbid_in(program: &mut HirProgram, required_by: FunctionId) {
        let copy = program
            .functions
            .iter()
            .find(|f| f.id == required_by)
            .map_or_else(String::new, |f| f.name.clone());
        record(move || {
            Decision {
            pass: "simd_multiversion",
            function: None,
            node: None,
            subject: Subject::FloatContraction,
            outcome: Outcome::Applied(Reason::FusionForbiddenForTheCopies),
            detail: format!(
                "every function rounds each multiply and add once, so the x86-64-v3 copy of `{copy}` answers the bits of the build, which has no fused multiply-add of its own"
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
