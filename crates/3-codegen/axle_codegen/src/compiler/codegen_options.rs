//! What the compiler tells codegen about one module.
//!
//! Entry: the [`Compiler`]'s intents and the unit being emitted. Exit: the
//! [`CodegenOptions`] that module is lowered under.
//!
//! Split from the pipeline because the two answer different questions: the
//! pipeline is an order of operations (lower, fold, redirect, verify), this is
//! a set of decisions whose reasons sit beside the field they justify.

use super::Compiler;
use crate::hir_codegen::{CodegenOptions, ReleaseSize};
use crate::units::UnitPlan;
use crate::TargetSpec;

impl Compiler {
    /// The options module `unit` is lowered under.
    pub(super) fn codegen_options(&self, unit: &UnitPlan) -> CodegenOptions {
        let (target_cpu, target_features) = self.effective_cpu_attrs();
        CodegenOptions {
            // A split unit cannot stamp `internal`: the symbol would be
            // invisible to the unit that calls it, and an `internal`
            // declaration of a body another unit owns is not valid IR.
            // `internalize_post_link` internalises the merged stdlib.
            internal_linkage_default: self.internal_linkage_default.is_internal()
                && unit.is_whole_program(),
            target_cpu,
            target_features,
            simd: self.simd_capabilities(),
            opt_level: self.opt_level,
            // The magic-divisor leaf call is safe only where the leaf is
            // folded (host) and the `{i64,i64}` return matches the target ABI
            // (SysV / AAPCS return it in registers; Win64 uses `sret`).
            runtime_div_magic_ok: self.effective_target() == TargetSpec::host()
                && !self.effective_target().is_windows(),
            // Pins the module's triple and data layout before the first
            // instruction exists; see `CodegenOptions::target`.
            target: Some(self.effective_target()),
            unit: unit.clone(),
            profile: self.profile(),
            // Only the stand-ins the allocator redirect installs read a
            // release's size, so it is computed exactly when the redirect runs.
            freed_size: if self.alloc_stats() {
                ReleaseSize::Reported
            } else {
                ReleaseSize::Unreported
            },
        }
    }
}
