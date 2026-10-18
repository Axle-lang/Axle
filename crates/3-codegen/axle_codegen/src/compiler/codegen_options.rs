//! What the compiler tells codegen about one module.
//!
//! Entry: the [`Compiler`]'s intents and the unit being emitted. Exit: the
//! [`CodegenOptions`] that module is lowered under.
//!
//! Split from the pipeline that calls it because the two answer different
//! questions. The pipeline is an order of operations — lower, fold, redirect,
//! verify — and this is a set of decisions, each with a reason that has
//! nothing to do with when it is read. Several of those reasons are
//! load-bearing and long; kept here they are one paragraph each beside the
//! field they justify, instead of thirty lines inside a call.

use super::Compiler;
use crate::hir_codegen::{CodegenOptions, ReleaseSize};
use crate::units::UnitPlan;
use crate::TargetSpec;

impl Compiler {
    /// The options module `unit` is lowered under.
    pub(super) fn codegen_options(&self, unit: &UnitPlan) -> CodegenOptions {
        let (target_cpu, target_features) = self.effective_cpu_attrs();
        CodegenOptions {
            // A split build cannot stamp `internal` here: the symbol would
            // be invisible to the unit that calls it, and an `internal`
            // declaration of a body another unit owns is not valid IR.
            // `internalize_post_link` still internalises the merged stdlib.
            internal_linkage_default: self.internal_linkage_default && unit.is_whole_program(),
            target_cpu,
            target_features,
            simd: self.simd_capabilities(),
            opt_level: self.opt_level,
            // The magic-divisor leaf call is safe only where the leaf is
            // folded (host) AND the `{i64,i64}` return matches the target
            // ABI (SysV / AAPCS return it in registers; Win64 uses `sret`).
            runtime_div_magic_ok: self.effective_target() == TargetSpec::host()
                && !self.effective_target().is_windows(),
            // The module's triple and data layout are pinned from this
            // before the first instruction exists — see
            // `CodegenOptions::target`.
            target: Some(self.effective_target()),
            unit: unit.clone(),
            profile: self.profile(),
            // The stand-in the allocator redirect installs is the only reader
            // of a release's size, so the size is computed exactly when the
            // redirect runs.
            freed_size: if self.alloc_stats() {
                ReleaseSize::Reported
            } else {
                ReleaseSize::Unreported
            },
        }
    }
}
