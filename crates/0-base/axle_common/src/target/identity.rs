//! What a compilation target *is* — one vocabulary, one copy.
//!
//! Every layer asks "which target is this build for" and none may disagree:
//! the project resolver picks which port of a module tree is part of the
//! compilation unit, sema drops the declarations a `@target(…)` does not
//! select, a back end picks a triple and a data layout, the link picks a
//! linker and a library-decoration scheme. A second type would be a drift
//! channel between "the source we compiled" and "the object we produced" —
//! the one disagreement no diagnostic could catch, because both halves would
//! be internally consistent.
//!
//! So there is one value, [`Target`], and it lives in this crate, beneath every
//! consumer: `axle_project` may not depend on a back end, and a back end may
//! not depend on the link. A
//! driver resolves it once, from `--target` or the host, and every layer is
//! handed the same one. [`TargetFacts`] is that target with one crate's
//! features beside it, which is what a [`TargetPredicate`] is tested against.
//!
//! The **triple table** is here with them: a triple is how a *user* names a
//! target — `--target`, and the `targets` a manifest promises — so every
//! layer reads it. Two tables would let a build reject a triple the manifest
//! accepts, or name a target in a diagnostic that no build could ask for.

use std::collections::BTreeSet;
use std::env;
use std::error::Error;
use std::fmt::{self, Display, Formatter};

/// Operating system / environment for the compilation target.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Platform {
    Windows,
    MacOs,
    Linux,
}

impl Platform {
    /// Every platform the compiler targets, in a stable order.
    ///
    /// A diagnostic listing the valid spellings builds its list from
    /// this, so a fourth platform cannot be added and left out of the
    /// message.
    pub const ALL: [Platform; 3] = [Platform::Windows, Platform::MacOs, Platform::Linux];

    /// The platform this compiler binary is running on.
    ///
    /// Total on purpose: every caller asks "what am I", and the answer must
    /// exist before any diagnostic can. A host outside [`Platform::ALL`] is a
    /// non-macOS Unix, which the Linux driver, library decoration and triple
    /// serve; a build script that must not guess reads the target through
    /// [`Target::of_cargo_build_env`], which refuses instead.
    pub fn host() -> Self {
        Self::from_rust_target_os(std::env::consts::OS).unwrap_or(Platform::Linux)
    }

    /// The platform a Rust `target_os` value builds for, or `None` when the
    /// compiler has no such platform.
    pub fn from_rust_target_os(target_os: &str) -> Option<Self> {
        match target_os {
            "windows" => Some(Platform::Windows),
            "macos" => Some(Platform::MacOs),
            "linux" => Some(Platform::Linux),
            _ => None,
        }
    }

    /// How a manifest spells this platform — `os = "windows"`.
    ///
    /// A lowercase bare word: it is a value a programmer types, so it
    /// follows the spelling of the rest of the manifest and not the
    /// triple's.
    pub fn name(&self) -> &'static str {
        match self {
            Platform::Windows => "windows",
            Platform::MacOs => "macos",
            Platform::Linux => "linux",
        }
    }

    /// The platform `name` spells, or `None` when it spells nothing.
    pub fn parse(name: &str) -> Option<Self> {
        Platform::ALL.into_iter().find(|p| p.name() == name)
    }

    /// Every spelling [`parse`](Self::parse) accepts — what a diagnostic
    /// lists when it rejects one.
    pub fn names() -> Vec<&'static str> {
        Platform::ALL.iter().map(Platform::name).collect()
    }
}

/// CPU architecture for the compilation target.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Arch {
    X86_64,
    Aarch64,
}

impl Arch {
    /// Every architecture the compiler targets, in a stable order.
    pub const ALL: [Arch; 2] = [Arch::X86_64, Arch::Aarch64];

    /// The architecture this compiler binary is running on.
    ///
    /// Total for the same reason as [`Platform::host`]. The fallback is never
    /// taken by a compiler that was built: the back end's build script reads
    /// its own target through [`Target::of_cargo_build_env`], which refuses an
    /// architecture outside [`Arch::ALL`].
    pub fn host() -> Self {
        Self::from_rust_target_arch(std::env::consts::ARCH).unwrap_or(Arch::X86_64)
    }

    /// The architecture a Rust `target_arch` value builds for, or `None` when
    /// the compiler has no such architecture.
    pub fn from_rust_target_arch(target_arch: &str) -> Option<Self> {
        match target_arch {
            "x86_64" => Some(Arch::X86_64),
            "aarch64" => Some(Arch::Aarch64),
            _ => None,
        }
    }

    /// The architecture `triple` names, or `None` when it names no target this
    /// compiler has.
    pub fn from_triple(triple: &str) -> Option<Self> {
        Target::from_triple(triple).map(|target| target.arch)
    }

    /// How a manifest spells this architecture — `arch = "aarch64"`.
    pub fn name(&self) -> &'static str {
        match self {
            Arch::X86_64 => "x86_64",
            Arch::Aarch64 => "aarch64",
        }
    }

    /// The architecture `name` spells, or `None`.
    pub fn parse(name: &str) -> Option<Self> {
        Arch::ALL.into_iter().find(|a| a.name() == name)
    }

    /// Every spelling [`parse`](Self::parse) accepts.
    pub fn names() -> Vec<&'static str> {
        Arch::ALL.iter().map(Arch::name).collect()
    }
}

// ============================================================================
// LLVM target triples — the one spelling of a target a user types
// ============================================================================

pub const TARGET_TRIPLE_WINDOWS_X86_64: &str = "x86_64-pc-windows-msvc";
pub const TARGET_TRIPLE_WINDOWS_AARCH64: &str = "aarch64-pc-windows-msvc";
// macOS triples carry no minimum-version suffix, so the linker picks the SDK
// default: a pinned baseline below what LLVM's libc++ ships against would fail
// to link, while bare `apple-darwin` lets the toolchain choose a sane minimum
// (a caller can still override via `--target` for an older deployment target).
pub const TARGET_TRIPLE_MACOS_X86_64: &str = "x86_64-apple-darwin";
pub const TARGET_TRIPLE_MACOS_AARCH64: &str = "aarch64-apple-darwin";
pub const TARGET_TRIPLE_LINUX_X86_64: &str = "x86_64-unknown-linux-gnu";
pub const TARGET_TRIPLE_LINUX_AARCH64: &str = "aarch64-unknown-linux-gnu";

/// The triple naming the target `os` on `arch`.
pub fn triple_for(os: Platform, arch: Arch) -> &'static str {
    match (os, arch) {
        (Platform::Windows, Arch::X86_64) => TARGET_TRIPLE_WINDOWS_X86_64,
        (Platform::Windows, Arch::Aarch64) => TARGET_TRIPLE_WINDOWS_AARCH64,
        (Platform::MacOs, Arch::X86_64) => TARGET_TRIPLE_MACOS_X86_64,
        (Platform::MacOs, Arch::Aarch64) => TARGET_TRIPLE_MACOS_AARCH64,
        (Platform::Linux, Arch::X86_64) => TARGET_TRIPLE_LINUX_X86_64,
        (Platform::Linux, Arch::Aarch64) => TARGET_TRIPLE_LINUX_AARCH64,
    }
}

/// The axes `triple` names, or `None` when it names no target this
/// compiler has. Lowercase only, and exact: a triple is a name, not a
/// pattern, and guessing at `x86_64-linux` would let a manifest promise
/// a target no build can ask for.
pub fn axes_of_triple(triple: &str) -> Option<(Platform, Arch)> {
    Platform::ALL
        .into_iter()
        .flat_map(|os| Arch::ALL.into_iter().map(move |arch| (os, arch)))
        .find(|(os, arch)| triple_for(*os, *arch) == triple)
}

/// Every triple this compiler targets, in a stable order — for a
/// diagnostic that has to list them. Built from the axes rather than
/// kept beside them, so a seventh cannot be added and left out.
pub fn all_triples() -> Vec<&'static str> {
    Platform::ALL
        .into_iter()
        .flat_map(|os| Arch::ALL.into_iter().map(move |arch| triple_for(os, arch)))
        .collect()
}

/// The target of a build: an operating system on an architecture.
///
/// Resolved once by the driver and handed down, so the port a module tree
/// compiles, the declarations sema keeps, the triple a back end emits against
/// and the linker the link runs are all decided from the same value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Target {
    /// The operating system being built for.
    pub os: Platform,
    /// The architecture being built for.
    pub arch: Arch,
}

impl Target {
    /// The machine this compiler runs on: what a build is for when no
    /// `--target` names another.
    pub fn host() -> Self {
        Self {
            os: Platform::host(),
            arch: Arch::host(),
        }
    }

    /// The target `triple` names, or `None` when it names no target this
    /// compiler has, so a driver refuses a `--target` or a manifest promise
    /// before anything is compiled for it.
    pub fn from_triple(triple: &str) -> Option<Self> {
        axes_of_triple(triple).map(|(os, arch)| Self { os, arch })
    }

    /// The triple naming this target.
    ///
    /// A diagnostic about a target says this rather than a label passed
    /// alongside: a caller that had to carry the name could carry the
    /// wrong one, and "no port applies to `host`" is what that looks
    /// like once it happens.
    pub fn triple(&self) -> &'static str {
        triple_for(self.os, self.arch)
    }

    /// Whether this target is Windows.
    pub fn is_windows(&self) -> bool {
        self.os == Platform::Windows
    }

    /// Whether this target is macOS.
    pub fn is_macos(&self) -> bool {
        self.os == Platform::MacOs
    }

    /// Whether this target is Linux.
    pub fn is_linux(&self) -> bool {
        self.os == Platform::Linux
    }

    /// Whether a function compiled for this target must probe a large frame
    /// itself.
    ///
    /// On unix a task's stack grows one guard-page fault at a time, so a frame
    /// that steps the stack pointer past the guard in one move writes into
    /// whatever is mapped below with no fault; probing walks it down a page at
    /// a time. Windows targets already do this walk through `__chkstk`.
    pub fn probes_its_own_stack(&self) -> bool {
        !self.is_windows()
    }

    /// The target cargo builds the current crate for, read from a build
    /// script's environment — never the machine running the script. A
    /// cross-built compiler embeds the blobs its build scripts compile, and a
    /// blob compiled for the build host carries that host's triple, layout
    /// and `@target(…)` selection into every program.
    ///
    /// The mapping is [`Platform::from_rust_target_os`] /
    /// [`Arch::from_rust_target_arch`], the one behind [`Target::host`], so a
    /// blob's target is the one the compiler embedding it calls its host. A
    /// target outside [`Platform::ALL`] / [`Arch::ALL`] is refused rather than
    /// served as Linux or x86_64: a blob compiled for the wrong triple is the
    /// failure a cross build hides.
    pub fn of_cargo_build_env() -> Result<Self, CargoTargetError> {
        Self::of_cargo_cfg(|variable| env::var(variable).ok())
    }

    /// [`of_cargo_build_env`](Self::of_cargo_build_env) over any lookup, so
    /// the mapping is tested without writing the process environment.
    fn of_cargo_cfg(lookup: impl Fn(&str) -> Option<String>) -> Result<Self, CargoTargetError> {
        let read =
            |variable: &'static str| lookup(variable).ok_or(CargoTargetError::Missing { variable });
        let os = read(CARGO_TARGET_OS_VAR)?;
        let arch = read(CARGO_TARGET_ARCH_VAR)?;
        let unsupported = |variable: &'static str, value: &str| CargoTargetError::Unsupported {
            variable,
            value: value.to_string(),
        };

        Ok(Self {
            os: Platform::from_rust_target_os(&os)
                .ok_or_else(|| unsupported(CARGO_TARGET_OS_VAR, &os))?,
            arch: Arch::from_rust_target_arch(&arch)
                .ok_or_else(|| unsupported(CARGO_TARGET_ARCH_VAR, &arch))?,
        })
    }
}

/// What one crate's build actually is — the facts a predicate is tested
/// against: the build's [`Target`], and the features enabled for that crate.
///
/// The target is the build's; the features are the crate's, because a
/// dependency's are declared in its own manifest and asked for by the edge
/// that names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetFacts {
    /// The target being built for.
    pub target: Target,
    /// The features enabled for this crate, by name.
    pub features: BTreeSet<String>,
}

impl From<Target> for TargetFacts {
    /// The facts of a build for `target` with no feature enabled.
    fn from(target: Target) -> Self {
        Self {
            target,
            features: BTreeSet::new(),
        }
    }
}

impl TargetFacts {
    /// The same facts with `features` enabled.
    pub fn with_features(mut self, features: BTreeSet<String>) -> Self {
        self.features = features;
        self
    }

    /// The facts of a build for this machine, with no feature enabled.
    pub fn host() -> Self {
        Self::from(Target::host())
    }

    /// The facts `triple` names, or `None` when it names no target this
    /// compiler has.
    pub fn from_triple(triple: &str) -> Option<Self> {
        Target::from_triple(triple).map(Self::from)
    }

    /// The triple these facts name.
    pub fn triple(&self) -> &'static str {
        self.target.triple()
    }
}

/// The variable cargo hands a build script naming the `target_os` of the
/// crate it builds.
pub const CARGO_TARGET_OS_VAR: &str = "CARGO_CFG_TARGET_OS";
/// The variable cargo hands a build script naming the `target_arch` of the
/// crate it builds.
pub const CARGO_TARGET_ARCH_VAR: &str = "CARGO_CFG_TARGET_ARCH";

/// Why [`Target::of_cargo_build_env`] could not name the target.
///
/// Cargo sets both variables for every build script, so `Missing` means the
/// code ran outside one: a wiring fault, refused rather than answered with the
/// host, which is exactly the wrong target a cross build hides. `Unsupported`
/// is a real target the compiler has no port of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CargoTargetError {
    /// The variable was unset or not valid UTF-8.
    Missing {
        /// The variable that carried no value.
        variable: &'static str,
    },
    /// The variable named an OS or architecture outside [`Platform::ALL`] /
    /// [`Arch::ALL`].
    Unsupported {
        /// The variable that carried the value.
        variable: &'static str,
        /// What cargo reported.
        value: String,
    },
}

impl Display for CargoTargetError {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            CargoTargetError::Missing { variable } => write!(f, "missing env var {variable}"),
            CargoTargetError::Unsupported { variable, value } => {
                write!(f, "{variable}={value} is not a target this compiler has")
            }
        }
    }
}

impl Error for CargoTargetError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_name_roundtrips_for_every_platform_and_arch() {
        for p in Platform::ALL {
            assert_eq!(Platform::parse(p.name()), Some(p));
        }
        for a in Arch::ALL {
            assert_eq!(Arch::parse(a.name()), Some(a));
        }
    }

    #[test]
    fn test_parse_rejects_a_value_that_is_not_an_axis_value() {
        assert_eq!(Platform::parse("linex"), None);
        assert_eq!(Platform::parse("Windows"), None);
        assert_eq!(Arch::parse("x86"), None);
    }

    #[test]
    fn test_host_is_one_of_the_declared_values() {
        assert!(Platform::ALL.contains(&Platform::host()));
        assert!(Arch::ALL.contains(&Arch::host()));
    }

    #[test]
    fn test_host_is_the_rust_target_this_binary_was_compiled_for() {
        let compiled_os = if cfg!(windows) {
            Platform::Windows
        } else if cfg!(target_os = "macos") {
            Platform::MacOs
        } else {
            Platform::Linux
        };
        let compiled_arch = if cfg!(target_arch = "aarch64") {
            Arch::Aarch64
        } else {
            Arch::X86_64
        };
        assert_eq!(Platform::host(), compiled_os);
        assert_eq!(Arch::host(), compiled_arch);
    }

    #[test]
    fn test_of_rust_target_reads_the_cargo_cfg_spellings() {
        assert_eq!(
            Platform::from_rust_target_os("windows"),
            Some(Platform::Windows)
        );
        assert_eq!(
            Platform::from_rust_target_os("macos"),
            Some(Platform::MacOs)
        );
        assert_eq!(
            Platform::from_rust_target_os("linux"),
            Some(Platform::Linux)
        );
        assert_eq!(Platform::from_rust_target_os("freebsd"), None);
        assert_eq!(Arch::from_rust_target_arch("x86_64"), Some(Arch::X86_64));
        assert_eq!(Arch::from_rust_target_arch("aarch64"), Some(Arch::Aarch64));
        assert_eq!(Arch::from_rust_target_arch("riscv64"), None);
    }

    fn cargo_env<'a>(vars: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |key: &str| {
            vars.iter()
                .find(|(name, _)| *name == key)
                .map(|(_, value)| (*value).to_string())
        }
    }

    #[test]
    fn test_of_cargo_cfg_reads_the_crate_target_not_the_host() {
        let facts = Target::of_cargo_cfg(cargo_env(&[
            (CARGO_TARGET_OS_VAR, "linux"),
            (CARGO_TARGET_ARCH_VAR, "aarch64"),
        ]));
        assert_eq!(
            facts,
            Ok(Target {
                os: Platform::Linux,
                arch: Arch::Aarch64
            })
        );
    }

    #[test]
    fn test_of_cargo_cfg_missing_variable_is_named_in_the_error() {
        let no_arch = Target::of_cargo_cfg(cargo_env(&[(CARGO_TARGET_OS_VAR, "windows")]));
        assert_eq!(
            no_arch,
            Err(CargoTargetError::Missing {
                variable: CARGO_TARGET_ARCH_VAR
            })
        );
        let no_os = Target::of_cargo_cfg(cargo_env(&[(CARGO_TARGET_ARCH_VAR, "x86_64")]));
        assert_eq!(
            no_os,
            Err(CargoTargetError::Missing {
                variable: CARGO_TARGET_OS_VAR
            })
        );
    }

    #[test]
    fn test_of_cargo_cfg_refuses_a_target_the_compiler_has_no_port_of() {
        let facts = Target::of_cargo_cfg(cargo_env(&[
            (CARGO_TARGET_OS_VAR, "freebsd"),
            (CARGO_TARGET_ARCH_VAR, "x86_64"),
        ]));
        assert_eq!(
            facts,
            Err(CargoTargetError::Unsupported {
                variable: CARGO_TARGET_OS_VAR,
                value: "freebsd".to_string()
            })
        );
    }
}
