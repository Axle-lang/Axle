//! The intents a [`Compiler`](super::Compiler) is configured with, each a
//! two-variant enum so a call site reads `with_profile(Profiling::On)` rather
//! than an unlabelled `true`.
//!
//! [`AllocStats`] and [`Profiling`] carry a `requested` bridge for the one
//! place a flag arrives as a `bool` (a parsed command line); past it, the enum.

/// Whether the compile produces a self-linked executable or a relocatable
/// artefact the user links later; drives `Compiler::reloc_mode`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum FinalArtifact {
    /// A relocatable object or bitcode blob: stays position-independent.
    #[default]
    Object,
    /// A final executable: an ELF/Linux target may drop PIC for a non-PIE link.
    Executable,
}

/// The linkage user functions get when nothing says otherwise.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum DefaultLinkage {
    /// Symbols stay visible, as the stdlib bitcode build needs for its
    /// post-link resolution.
    #[default]
    External,
    /// Every user function but `main` is internal to the module (a split unit
    /// still keeps its symbols external).
    Internal,
}

impl DefaultLinkage {
    /// Whether user functions are stamped internal.
    pub(crate) fn is_internal(self) -> bool {
        self == Self::Internal
    }
}

/// Which CPU a build is tuned for.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NativeTuning {
    /// The effective target's portable baseline.
    #[default]
    Portable,
    /// The machine the compiler runs on, where that is the target.
    Host,
}

impl NativeTuning {
    /// Whether the host CPU was asked for.
    pub(crate) fn is_host(self) -> bool {
        self == Self::Host
    }
}

/// Where the runtime's native hot leaves go in an optimised host build.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NativeLeaves {
    /// Folded into the module, so the inliner sees them.
    #[default]
    Folded,
    /// Left as calls into the staticlib. The leaves are IR compiled for the
    /// machine that built the compiler, so a module without them holds only
    /// what Axle emitted: the same text for one target on every build host.
    OutOfLine,
}

/// Whether the build counts its allocations.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum AllocStats {
    /// Allocator calls are untouched.
    #[default]
    Off,
    /// Allocator calls are redirected onto the runtime's counting stand-ins.
    On,
}

impl AllocStats {
    /// The intent a command-line flag states.
    pub fn requested(flag: bool) -> Self {
        match flag {
            true => Self::On,
            false => Self::Off,
        }
    }

    pub(crate) fn is_on(self) -> bool {
        self == Self::On
    }
}

/// Whether the build carries the profiler's hooks.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Profiling {
    /// No hooks are emitted.
    #[default]
    Off,
    /// Every function reports entry and exit; implies the allocator redirect.
    On,
}

impl Profiling {
    /// The intent a command-line flag states.
    pub fn requested(flag: bool) -> Self {
        match flag {
            true => Self::On,
            false => Self::Off,
        }
    }

    pub(crate) fn is_on(self) -> bool {
        self == Self::On
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A relocatable artefact is the default: an unconfigured compile must stay
    /// position-independent, since the user links its output later.
    #[test]
    fn test_final_artifact_defaults_to_a_relocatable_object() {
        assert_eq!(FinalArtifact::default(), FinalArtifact::Object);
        assert_ne!(FinalArtifact::default(), FinalArtifact::Executable);
    }

    /// External is the default linkage and the only one that reports not
    /// internal; the stdlib build depends on that answer staying `false`.
    #[test]
    fn test_default_linkage_defaults_to_external_and_only_internal_is_internal() {
        assert_eq!(DefaultLinkage::default(), DefaultLinkage::External);
        assert!(!DefaultLinkage::External.is_internal());
        assert!(DefaultLinkage::Internal.is_internal());
    }

    /// Portable is the default tuning, so an ordinary build never picks up the
    /// host CPU; only the explicit `Host` answers `is_host`.
    #[test]
    fn test_native_tuning_defaults_to_portable_and_only_host_is_host() {
        assert_eq!(NativeTuning::default(), NativeTuning::Portable);
        assert!(!NativeTuning::Portable.is_host());
        assert!(NativeTuning::Host.is_host());
    }

    /// A `true` flag from the command line is the one place a bool becomes an
    /// intent; it must map to `On`, not to the default.
    #[test]
    fn test_alloc_stats_requested_true_is_on_and_false_is_off() {
        assert_eq!(AllocStats::requested(true), AllocStats::On);
        assert_eq!(AllocStats::requested(false), AllocStats::Off);
        assert!(AllocStats::requested(true).is_on());
        assert!(!AllocStats::requested(false).is_on());
    }

    /// The profiler flag follows the same bridge as the allocator flag: a
    /// swapped branch would turn a profiling build's hooks on for a plain one.
    #[test]
    fn test_profiling_requested_true_is_on_and_false_is_off() {
        assert_eq!(Profiling::requested(true), Profiling::On);
        assert_eq!(Profiling::requested(false), Profiling::Off);
        assert!(Profiling::requested(true).is_on());
        assert!(!Profiling::requested(false).is_on());
    }

    /// Both counting intents are off unless asked for; the allocator redirect
    /// and the profiler hooks rewrite the emitted IR, so their default must
    /// leave it byte-identical.
    #[test]
    fn test_alloc_stats_and_profiling_default_to_off() {
        assert_eq!(AllocStats::default(), AllocStats::Off);
        assert_eq!(Profiling::default(), Profiling::Off);
        assert!(!AllocStats::default().is_on());
        assert!(!Profiling::default().is_on());
    }

    /// Host tuning and the internal linkage are the two intents that change the
    /// emitted module's shape; neither may collapse onto its default variant.
    #[test]
    fn test_non_default_intents_are_distinct_from_their_defaults() {
        assert_ne!(NativeTuning::Host, NativeTuning::default());
        assert_ne!(DefaultLinkage::Internal, DefaultLinkage::default());
    }

    /// The `On` variant of each counting intent is the one `is_on` reports; a
    /// profiler that reported `Off` on `On` would silently drop its hooks.
    #[test]
    fn test_on_variants_report_on_and_off_variants_do_not() {
        assert!(AllocStats::On.is_on());
        assert!(Profiling::On.is_on());
        assert!(!AllocStats::Off.is_on());
        assert!(!Profiling::Off.is_on());
    }
}
