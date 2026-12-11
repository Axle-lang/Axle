//! What the compiler tells codegen about one module.
//!
//! Entry: the [`Compiler`]'s intents and the unit being emitted. Exit: the
//! [`CodegenOptions`] that module is lowered under.
//!
//! Split from the pipeline because the two answer different questions: the
//! pipeline is an order of operations (lower, fold, redirect, verify), this is
//! a set of decisions whose reasons sit beside the field they justify.

use axle_common::target::Target;

use axle_codegen_lowering::units::UnitPlan;
use axle_codegen_lowering::{CodegenOptions, ReleaseSize};

use super::Compiler;

impl Compiler {
    /// The options module `unit` is lowered under.
    pub(super) fn codegen_options(&self, unit: &UnitPlan) -> CodegenOptions {
        let cpu_attrs = self.effective_cpu_attrs();
        CodegenOptions {
            // A split unit cannot stamp `internal`: the symbol would be
            // invisible to the unit that calls it, and an `internal`
            // declaration of a body another unit owns is not valid IR.
            // `internalize_post_link` internalises the merged stdlib.
            internal_linkage_default: self.internal_linkage_default.is_internal()
                && unit.is_whole_program(),
            target_cpu: cpu_attrs.cpu,
            target_features: cpu_attrs.features,
            simd: self.simd_capabilities(),
            opt_level: self.opt_level,

            // The magic-divisor leaf call is safe only where the leaf is
            // folded (host) and the `{i64,i64}` return matches the target ABI
            // (SysV / AAPCS return it in registers; Win64 uses `sret`).
            runtime_div_magic_ok: self.effective_target() == Target::host()
                && !self.effective_target().is_windows(),
            vector_kernels: self.vector_kernels(),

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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compiler::{AllocStats, DefaultLinkage, Profiling};
    use axle_common::target::{Arch, Platform};

    use axle_codegen_lowering::units::{BodyRole, BodySelection};

    /// A two-body split unit: a split never owns the whole program, which is the
    /// case the internal-linkage rule must refuse.
    fn split_unit() -> UnitPlan {
        UnitPlan {
            bodies: BodySelection::Selected(vec![BodyRole::Owned, BodyRole::Absent].into()),
            ..Default::default()
        }
    }

    /// Internal linkage is stamped only on the whole program: a split unit that
    /// stamped `internal` would hide a symbol another unit calls, so the same
    /// intent must answer differently for the two plans.
    #[test]
    fn test_codegen_options_internal_default_applies_only_to_a_whole_program_unit() {
        let compiler = Compiler::new("p").with_internal_linkage_default(DefaultLinkage::Internal);
        assert!(
            compiler
                .codegen_options(&UnitPlan::whole_program())
                .internal_linkage_default
        );
        assert!(
            !compiler
                .codegen_options(&split_unit())
                .internal_linkage_default
        );
    }

    /// The default linkage keeps user symbols external on every plan, which is
    /// what the stdlib bitcode build's post-link resolution depends on.
    #[test]
    fn test_codegen_options_external_default_never_stamps_internal() {
        let compiler = Compiler::new("p");
        assert!(
            !compiler
                .codegen_options(&UnitPlan::whole_program())
                .internal_linkage_default
        );
    }

    /// A release states its size only where the allocator redirect reads it;
    /// every other build pays nothing for a number nothing reads.
    #[test]
    fn test_codegen_options_freed_size_is_reported_only_under_the_redirect() {
        let plain = Compiler::new("p").codegen_options(&UnitPlan::whole_program());
        assert_eq!(plain.freed_size, ReleaseSize::Unreported);
        let counted = Compiler::new("p")
            .with_alloc_stats(AllocStats::On)
            .codegen_options(&UnitPlan::whole_program());
        assert_eq!(counted.freed_size, ReleaseSize::Reported);
    }

    /// A profiling build redirects the allocator too, so it must report sizes
    /// as well; the release path cannot tell which intent asked for the redirect.
    #[test]
    fn test_codegen_options_profiling_build_reports_the_freed_size() {
        let options = Compiler::new("p")
            .with_profile(Profiling::On)
            .codegen_options(&UnitPlan::whole_program());
        assert!(options.profile);
        assert_eq!(options.freed_size, ReleaseSize::Reported);
    }

    /// The module is pinned to the effective target before its first
    /// instruction, so the options must carry the target the compiler resolved.
    #[test]
    fn test_codegen_options_pins_the_effective_target() {
        let named = Target {
            os: Platform::Linux,
            arch: Arch::X86_64,
        };
        let options = Compiler::new("p")
            .with_target(named)
            .codegen_options(&UnitPlan::whole_program());
        assert_eq!(options.target, Some(named));
    }
}
