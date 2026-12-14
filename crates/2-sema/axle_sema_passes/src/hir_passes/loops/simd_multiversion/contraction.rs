//! The program-wide float contract that keeps every CPU level answering the same
//! bits.
//!
//! Entry: a program that has CPU-level copies on a build with no FMA unit of its
//! own. Exit: no function licenses a fusion to one rounding.

use axle_hir_core::verdict::FpMode;

use axle_hir::program::HirProgram;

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
    /// per operation.
    pub(super) fn forbid_in(program: &mut HirProgram) {
        for function in &mut program.functions {
            function.fp_mode = match function.fp_mode {
                FpMode::Contract | FpMode::Strict => FpMode::Strict,
                FpMode::Fast => FpMode::Fast,
            };
        }
    }
}
