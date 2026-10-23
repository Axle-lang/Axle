//! The intents a [`Compiler`](super::Compiler) is configured with, each a
//! two-variant enum so a call site reads `with_profile(Profiling::On)` rather
//! than an unlabelled `true`.
//!
//! `AllocStats` and `Profiling` carry a `requested` bridge for the one place a
//! flag arrives as a `bool` (a parsed command line); past it, the enum.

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
        if flag {
            Self::On
        } else {
            Self::Off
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
        if flag {
            Self::On
        } else {
            Self::Off
        }
    }

    pub(crate) fn is_on(self) -> bool {
        self == Self::On
    }
}
