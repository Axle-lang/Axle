//! Which CPU and feature set the emitted code targets.
//!
//! Entry: the [`Compiler`]'s target, its explicit `--target-cpu` /
//! `--target-features` and its [`NativeTuning`]. Exit: one [`CpuAttrs`] pair,
//! read by the per-function attributes, the pass and emit machines and the
//! [`SimdCapabilities`] sema plans lanes against, so the three cannot disagree.

use std::sync::OnceLock;

use axle_common::target::{Arch, Target};
use axle_common::SimdCapabilities;

use axle_codegen_llvm_kernel::machine;

use super::Compiler;

/// Whether a compile may tune for the machine it is running on.
///
/// `Refused` is the conservative answer: the target's portable baseline costs
/// the instructions a tight loop would have used, where `Allowed` on a foreign
/// target costs a `SIGILL` nothing reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum HostTuning {
    /// The host CPU and features are used.
    Allowed,
    /// The target's portable baseline is used.
    Refused,
}

/// The CPU name and feature string a build stamps on its code. An axis left
/// `None` stamps nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct CpuAttrs {
    pub(super) cpu: Option<String>,
    pub(super) features: Option<String>,
}

impl CpuAttrs {
    /// A pair as the kernel answers it, where an empty string says "none".
    fn from_kernel((cpu, features): (String, String)) -> Self {
        Self {
            cpu: non_empty(cpu),
            features: non_empty(features),
        }
    }

    /// The host CPU and its features, cached for the process lifetime: the LLVM
    /// scrape is costly and long-running consumers (LSP, test harnesses) ask
    /// repeatedly.
    fn of_host() -> Self {
        static CACHE: OnceLock<CpuAttrs> = OnceLock::new();
        CACHE
            .get_or_init(|| Self::from_kernel(machine::host_cpu()))
            .clone()
    }

    /// The target's portable baseline pair: the architecture's baseline CPU
    /// name (`x86-64-v2` / `generic`) and its one feature correction
    /// (`-fast-shld-rotate` on x86-64, nothing on AArch64).
    fn baseline_of(arch: Arch) -> Self {
        Self::from_kernel(machine::baseline_cpu(arch))
    }
}

fn non_empty(text: String) -> Option<String> {
    match text.is_empty() {
        true => None,
        false => Some(text),
    }
}

impl Compiler {
    /// Whether this compile may tune for the machine it is running on.
    ///
    /// `Allowed` only when [`Compiler::with_native_tuning`] (`--target-cpu
    /// native`) was asked **and** the effective target is the host. The host
    /// CPU name and features (`+avx512f`, …) handed to a cross-compile target
    /// make the backend emit instructions the *target* CPU may not implement:
    /// a runtime `SIGILL` with no diagnostic in the build. Otherwise `Refused`,
    /// and the target's portable baseline applies.
    ///
    /// The pass/emit machine and the per-fn attribute pair both read this
    /// through [`Compiler::effective_cpu_attrs`], so it is asked once.
    pub(super) fn host_tuning(&self) -> HostTuning {
        let tuned_for_host =
            self.native_tuning.is_host() && self.effective_target() == Target::host();
        match tuned_for_host {
            true => HostTuning::Allowed,
            false => HostTuning::Refused,
        }
    }

    /// The pair for an axis no explicit `--target-cpu` / `--target-features`
    /// named: the host's under [`Compiler::host_tuning`], otherwise the
    /// target's portable baseline at **every** optimisation level, so an `-O2`
    /// artefact is no more host-bound than an `-O0` one.
    fn default_cpu_attrs(&self) -> CpuAttrs {
        match self.host_tuning() {
            HostTuning::Allowed => CpuAttrs::of_host(),
            HostTuning::Refused => CpuAttrs::baseline_of(self.effective_target().arch),
        }
    }

    /// The pair the emit paths use: an explicit `--target-cpu` wins the CPU
    /// axis and an explicit `--target-features` the feature axis, each falling
    /// back to [`Self::default_cpu_attrs`] where it names nothing.
    pub(super) fn effective_cpu_attrs(&self) -> CpuAttrs {
        let default = self.default_cpu_attrs();
        CpuAttrs {
            cpu: self.target_cpu.clone().or(default.cpu),
            features: self.target_features.clone().or(default.features),
        }
    }

    /// The SIMD capabilities of the code this compiler emits, derived from the
    /// pair `Self::effective_cpu_attrs` stamps on every function, so the lane
    /// widths and FMA licence sema plans against are the target's — the build
    /// machine's only when the build asked to be tuned for it.
    pub fn simd_capabilities(&self) -> SimdCapabilities {
        let attrs = self.effective_cpu_attrs();
        SimdCapabilities::from_target(
            self.effective_target().arch,
            attrs.cpu.as_deref(),
            attrs.features.as_deref(),
        )
    }
}

#[cfg(test)]
mod tests {
    use axle_common::target::{Arch, Platform, Target};

    use super::{CpuAttrs, HostTuning};
    use crate::compiler::{Compiler, NativeTuning};

    fn x86_compiler() -> Compiler {
        Compiler::new("simd_caps_test").with_target(Target {
            os: Platform::Linux,
            arch: Arch::X86_64,
        })
    }

    /// The architecture other than the host's, so a cross-target case is real on
    /// whatever machine runs the suite.
    fn foreign_arch() -> Arch {
        match Target::host().arch == Arch::X86_64 {
            true => Arch::Aarch64,
            false => Arch::X86_64,
        }
    }

    /// The default build targets the portable baseline whatever machine
    /// compiles it: 128-bit lanes, no AVX, no FMA.
    #[test]
    fn test_simd_capabilities_default_build_is_the_portable_baseline() {
        let caps = x86_compiler().simd_capabilities();
        assert_eq!(caps.max_lane_bits(), 128);
        assert!(!caps.has_avx2 && !caps.has_fma);
    }

    #[test]
    fn test_simd_capabilities_explicit_cpu_and_features_follow_the_target() {
        let v3 = x86_compiler().with_target_cpu_attrs(Some("x86-64-v3".to_string()), None);
        assert!(v3.simd_capabilities().has_fma);
        assert_eq!(v3.simd_capabilities().max_lane_bits(), 256);
        let widened = x86_compiler().with_target_cpu_attrs(None, Some("+avx2".to_string()));
        assert_eq!(widened.simd_capabilities().max_lane_bits(), 256);
    }

    /// A cross-compile never inherits the host's features, even when the build
    /// asked to be tuned for the host.
    #[test]
    fn test_simd_capabilities_native_tuning_on_a_foreign_target_stays_baseline() {
        let compiler = Compiler::new("simd_caps_foreign")
            .with_target(Target {
                os: Platform::Linux,
                arch: foreign_arch(),
            })
            .with_native_tuning(NativeTuning::Host);
        let caps = compiler.simd_capabilities();
        assert_eq!(caps.max_lane_bits(), 128);
    }

    /// A native build on a foreign target is refused: the host CPU would emit
    /// instructions the target may not implement.
    #[test]
    fn test_host_tuning_native_on_a_foreign_target_is_refused() {
        let compiler = Compiler::new("host_tuning_foreign")
            .with_target(Target {
                os: Platform::Linux,
                arch: foreign_arch(),
            })
            .with_native_tuning(NativeTuning::Host);
        assert_eq!(compiler.host_tuning(), HostTuning::Refused);
    }

    /// A native build on the host target is the one case that may use the host CPU.
    #[test]
    fn test_host_tuning_native_on_the_host_target_is_allowed() {
        let compiler = Compiler::new("host_tuning_host")
            .with_target(Target::host())
            .with_native_tuning(NativeTuning::Host);
        assert_eq!(compiler.host_tuning(), HostTuning::Allowed);
    }

    /// The default build is portable, so it never reads the host CPU even on the
    /// host target.
    #[test]
    fn test_host_tuning_default_build_is_refused_on_the_host_target() {
        let compiler = Compiler::new("host_tuning_default").with_target(Target::host());
        assert_eq!(compiler.host_tuning(), HostTuning::Refused);
    }

    /// An explicit `--target-cpu` names the CPU axis only: the feature axis keeps
    /// the target's baseline, as the documented fallback says.
    #[test]
    fn test_effective_cpu_attrs_explicit_cpu_keeps_the_baseline_features() {
        let baseline = CpuAttrs::baseline_of(Arch::X86_64);
        assert!(
            baseline.features.is_some(),
            "the x86-64 baseline carries a feature correction"
        );
        let compiler = x86_compiler().with_target_cpu_attrs(Some("x86-64-v3".to_string()), None);
        let attrs = compiler.effective_cpu_attrs();
        assert_eq!(attrs.cpu.as_deref(), Some("x86-64-v3"));
        assert_eq!(attrs.features, baseline.features);
    }

    /// An explicit `--target-features` names the feature axis only: the CPU keeps
    /// the target's baseline.
    #[test]
    fn test_effective_cpu_attrs_explicit_features_keep_the_baseline_cpu() {
        let baseline = CpuAttrs::baseline_of(Arch::X86_64);
        let compiler = x86_compiler().with_target_cpu_attrs(None, Some("+avx2".to_string()));
        let attrs = compiler.effective_cpu_attrs();
        assert_eq!(attrs.cpu, baseline.cpu);
        assert_eq!(attrs.features.as_deref(), Some("+avx2"));
    }

    /// Both axes named: each explicit value is the one stamped.
    #[test]
    fn test_effective_cpu_attrs_explicit_cpu_and_features_are_both_stamped() {
        let compiler = x86_compiler()
            .with_target_cpu_attrs(Some("x86-64-v4".to_string()), Some("+avx512f".to_string()));
        let attrs = compiler.effective_cpu_attrs();
        assert_eq!(attrs.cpu.as_deref(), Some("x86-64-v4"));
        assert_eq!(attrs.features.as_deref(), Some("+avx512f"));
    }

    /// The AArch64 baseline names a CPU and stamps no feature correction.
    #[test]
    fn test_baseline_aarch64_stamps_no_feature_correction() {
        assert_eq!(CpuAttrs::baseline_of(Arch::Aarch64).features, None);
    }
}
