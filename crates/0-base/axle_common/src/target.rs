//! What a compilation target *is* — one vocabulary, one copy.
//!
//! Two layers ask "which target is this build for" and must never
//! disagree: codegen picks a triple, a linker and a library-decoration
//! scheme from it, and the project resolver picks which port of a module
//! tree is part of the compilation unit. A second enum would be a drift
//! channel between "the object we produced" and "the source we compiled"
//! — the one disagreement no diagnostic could catch, because both halves
//! would be internally consistent.
//!
//! It lives in L0 for that reason: `axle_project` may not depend on
//! `axle_codegen` (R-01…R-09), so the shared vocabulary descends to the
//! crate they both already sit above. `axle_codegen::TargetSpec` pairs
//! [`Platform`] with [`Arch`] and adds what only a backend needs — a
//! linker, a library-decoration scheme.
//!
//! The **triple table** is here with them, for the same reason the enums
//! are: a triple is how a *user* names a target — `--target`, and the
//! `targets` a manifest promises — so both layers read it. Codegen hands
//! it to LLVM, the resolver parses a promise and prints the target that
//! has no port. Two tables would let a build reject a triple the
//! manifest accepts, or name a target in a diagnostic that no build
//! could ask for.
//!
//! # The predicate
//!
//! [`TargetPredicate`] is how a project says *when* something applies —
//! a port in `axle.toml`, and later a `@target(…)` on a declaration. Its
//! grammar is deliberately tiny: a value set per axis, and a set of
//! required features. **No negation, no `any` / `all`, no nesting.**
//!
//! That is not minimalism for its own sake. Every predicate here is a
//! rectangle in the axis product space, so "does A cover B", "do A and B
//! overlap" and "is A narrower than B" are all decidable by set
//! containment. Free boolean algebra — which is what makes a `cfg`
//! expression unreadable — has none of those properties, and without
//! them a compiler cannot tell a project that one of its ports has a
//! hole.

use std::cmp::Ordering;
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
    /// [`TargetFacts::of_cargo_build_env`], which refuses instead.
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
    /// Total for the same reason as [`Platform::host`]: an unrecognised host
    /// answers x86_64 silently here, and `TargetSpec::host` is where the user
    /// is warned, because that is where a target was asked for.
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

/// What a build actually is — the facts a predicate is tested against.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetFacts {
    /// The operating system being built for.
    pub os: Platform,
    /// The architecture being built for.
    pub arch: Arch,
    /// The features enabled for this build, by name.
    pub features: BTreeSet<String>,
}

impl TargetFacts {
    /// The facts of a build for `os` on `arch` with no feature enabled.
    pub fn new(os: Platform, arch: Arch) -> Self {
        Self {
            os,
            arch,
            features: BTreeSet::new(),
        }
    }

    /// The same facts with `features` enabled.
    pub fn with_features(mut self, features: BTreeSet<String>) -> Self {
        self.features = features;
        self
    }

    /// The facts of a build for this machine, with no feature enabled.
    pub fn host() -> Self {
        Self::new(Platform::host(), Arch::host())
    }

    /// The facts of the target cargo builds the current crate for, read
    /// from a build script's environment — never the machine running the
    /// script. A cross-built compiler embeds the blobs its build scripts
    /// compile, and a blob compiled for the build host carries that host's
    /// triple, layout and `@target(…)` selection into every program.
    ///
    /// The mapping is [`Platform::from_rust_target_os`] /
    /// [`Arch::from_rust_target_arch`], the one behind [`TargetFacts::host`],
    /// so a blob's target is the one the compiler embedding it calls its
    /// host. A target outside [`Platform::ALL`] / [`Arch::ALL`] is refused
    /// rather than served as Linux or x86_64: a blob compiled for the wrong
    /// triple is the failure a cross build hides.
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
        Ok(Self::new(
            Platform::from_rust_target_os(&os)
                .ok_or_else(|| unsupported(CARGO_TARGET_OS_VAR, &os))?,
            Arch::from_rust_target_arch(&arch)
                .ok_or_else(|| unsupported(CARGO_TARGET_ARCH_VAR, &arch))?,
        ))
    }

    /// The facts `triple` names, or `None` when it names no target this
    /// compiler has.
    pub fn from_triple(triple: &str) -> Option<Self> {
        axes_of_triple(triple).map(|(os, arch)| Self::new(os, arch))
    }

    /// The triple these facts name.
    ///
    /// A diagnostic about a target says this rather than a label passed
    /// alongside: a caller that had to carry the name could carry the
    /// wrong one, and "no port applies to `host`" is what that looks
    /// like once it happens.
    pub fn triple(&self) -> &'static str {
        triple_for(self.os, self.arch)
    }
}

/// The variable cargo hands a build script naming the `target_os` of the
/// crate it builds.
pub const CARGO_TARGET_OS_VAR: &str = "CARGO_CFG_TARGET_OS";
/// The variable cargo hands a build script naming the `target_arch` of the
/// crate it builds.
pub const CARGO_TARGET_ARCH_VAR: &str = "CARGO_CFG_TARGET_ARCH";

/// Why [`TargetFacts::of_cargo_build_env`] could not name the target.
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

/// When something applies — a rectangle in the axis product space.
///
/// An absent axis means "any value"; a present one lists the values that
/// satisfy it. `features` is different in kind: it is a set of
/// requirements, **all** of which must hold, so adding one narrows the
/// predicate where adding an `os` value widens it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TargetPredicate {
    /// Operating systems this applies to; `None` is every one.
    pub os: Option<Vec<Platform>>,
    /// Architectures this applies to; `None` is every one.
    pub arch: Option<Vec<Arch>>,
    /// Features that must all be enabled. Empty requires nothing.
    pub features: Vec<String>,
}

impl Display for TargetPredicate {
    /// The predicate as a manifest spells it — `os = windows`,
    /// `os = linux, feature = wayland`, or `any` for the empty one.
    ///
    /// Rendered from the axes rather than kept as the written text, so a
    /// listing cannot show a condition the compiler is not testing.
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let mut parts: Vec<String> = Vec::new();
        if let Some(os) = &self.os {
            let names: Vec<&str> = os.iter().map(|p| p.name()).collect();
            parts.push(format!("os = {}", names.join(" | ")));
        }
        if let Some(arch) = &self.arch {
            let names: Vec<&str> = arch.iter().map(|a| a.name()).collect();
            parts.push(format!("arch = {}", names.join(" | ")));
        }
        for feature in &self.features {
            parts.push(format!("feature = {feature}"));
        }
        if parts.is_empty() {
            return write!(f, "any");
        }
        write!(f, "{}", parts.join(", "))
    }
}

impl TargetPredicate {
    /// The predicate that applies to everything.
    pub fn any() -> Self {
        Self::default()
    }

    /// Whether this predicate holds for `facts`.
    pub fn holds(&self, facts: &TargetFacts) -> bool {
        let os_ok = match &self.os {
            None => true,
            Some(set) => set.contains(&facts.os),
        };
        let arch_ok = match &self.arch {
            None => true,
            Some(set) => set.contains(&facts.arch),
        };
        let features_ok = self.features.iter().all(|f| facts.features.contains(f));
        os_ok && arch_ok && features_ok
    }

    /// Whether every target this predicate accepts, `other` accepts too.
    ///
    /// Set containment on each axis, which is what makes the specificity
    /// question decidable at all: a value axis contains when its set is a
    /// superset (or absent, meaning all), and the feature axis contains
    /// when its requirement set is a *subset* — requiring less accepts
    /// more.
    fn accepts_everything_of(&self, other: &Self) -> bool {
        fn covers<T: PartialEq>(broad: &Option<Vec<T>>, narrow: &Option<Vec<T>>) -> bool {
            match (broad, narrow) {
                (None, _) => true,
                (Some(_), None) => false,
                (Some(b), Some(n)) => n.iter().all(|v| b.contains(v)),
            }
        }
        covers(&self.os, &other.os)
            && covers(&self.arch, &other.arch)
            && self.features.iter().all(|f| other.features.contains(f))
    }

    /// How this predicate compares to `other` in **specificity**:
    /// `Greater` when it is strictly narrower, `Less` when it is strictly
    /// broader, `Equal` when they accept the same targets.
    ///
    /// `None` is the answer that matters: the two overlap and neither
    /// contains the other, so there is no reason to prefer either. That
    /// is an ambiguity for the author to resolve, never a tie the
    /// compiler breaks on its own — a rule that picked one would make
    /// which code compiles depend on a declaration order nobody wrote
    /// down.
    pub fn specificity_cmp(&self, other: &Self) -> Option<Ordering> {
        match (
            self.accepts_everything_of(other),
            other.accepts_everything_of(self),
        ) {
            (true, true) => Some(Ordering::Equal),
            (true, false) => Some(Ordering::Less),
            (false, true) => Some(Ordering::Greater),
            (false, false) => None,
        }
    }
}

pub use crate::target_axis as axis;

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(os: Platform, arch: Arch, features: &[&str]) -> TargetFacts {
        TargetFacts::new(os, arch)
            .with_features(features.iter().map(|s| (*s).to_string()).collect())
    }

    fn on(os: Platform) -> TargetPredicate {
        TargetPredicate {
            os: Some(vec![os]),
            ..TargetPredicate::any()
        }
    }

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
        let facts = TargetFacts::of_cargo_cfg(cargo_env(&[
            (CARGO_TARGET_OS_VAR, "linux"),
            (CARGO_TARGET_ARCH_VAR, "aarch64"),
        ]));
        assert_eq!(facts, Ok(TargetFacts::new(Platform::Linux, Arch::Aarch64)));
    }

    #[test]
    fn test_of_cargo_cfg_missing_variable_is_named_in_the_error() {
        let no_arch = TargetFacts::of_cargo_cfg(cargo_env(&[(CARGO_TARGET_OS_VAR, "windows")]));
        assert_eq!(
            no_arch,
            Err(CargoTargetError::Missing {
                variable: CARGO_TARGET_ARCH_VAR
            })
        );
        let no_os = TargetFacts::of_cargo_cfg(cargo_env(&[(CARGO_TARGET_ARCH_VAR, "x86_64")]));
        assert_eq!(
            no_os,
            Err(CargoTargetError::Missing {
                variable: CARGO_TARGET_OS_VAR
            })
        );
    }

    #[test]
    fn test_of_cargo_cfg_refuses_a_target_the_compiler_has_no_port_of() {
        let facts = TargetFacts::of_cargo_cfg(cargo_env(&[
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

    #[test]
    fn test_an_empty_predicate_holds_everywhere() {
        assert!(TargetPredicate::any().holds(&facts(Platform::Linux, Arch::Aarch64, &[])));
        assert!(TargetPredicate::any().holds(&facts(Platform::Windows, Arch::X86_64, &[])));
    }

    #[test]
    fn test_a_value_axis_holds_only_for_its_values() {
        let p = on(Platform::Linux);
        assert!(p.holds(&facts(Platform::Linux, Arch::X86_64, &[])));
        assert!(!p.holds(&facts(Platform::Windows, Arch::X86_64, &[])));
    }

    #[test]
    fn test_every_required_feature_must_be_enabled() {
        let p = TargetPredicate {
            features: vec!["gpu".into(), "gl".into()],
            ..TargetPredicate::any()
        };
        assert!(p.holds(&facts(Platform::Linux, Arch::X86_64, &["gpu", "gl"])));
        assert!(!p.holds(&facts(Platform::Linux, Arch::X86_64, &["gpu"])));
    }

    #[test]
    fn test_a_pinned_axis_is_more_specific_than_an_absent_one() {
        assert_eq!(
            on(Platform::Linux).specificity_cmp(&TargetPredicate::any()),
            Some(Ordering::Greater)
        );
        assert_eq!(
            TargetPredicate::any().specificity_cmp(&on(Platform::Linux)),
            Some(Ordering::Less)
        );
    }

    #[test]
    fn test_a_required_feature_narrows_rather_than_widens() {
        let linux = on(Platform::Linux);
        let linux_wayland = TargetPredicate {
            features: vec!["wayland".into()],
            ..on(Platform::Linux)
        };
        assert_eq!(
            linux_wayland.specificity_cmp(&linux),
            Some(Ordering::Greater),
            "requiring more accepts less"
        );
    }

    /// The answer the whole design turns on: two predicates that overlap
    /// with neither containing the other have no order, so a caller must
    /// refuse rather than pick.
    #[test]
    fn test_overlapping_predicates_with_no_containment_are_incomparable() {
        let linux = on(Platform::Linux);
        let aarch64 = TargetPredicate {
            arch: Some(vec![Arch::Aarch64]),
            ..TargetPredicate::any()
        };
        assert_eq!(linux.specificity_cmp(&aarch64), None);
        assert_eq!(aarch64.specificity_cmp(&linux), None);
    }

    #[test]
    fn test_disjoint_predicates_are_also_incomparable() {
        assert_eq!(
            on(Platform::Linux).specificity_cmp(&on(Platform::Windows)),
            None
        );
    }

    #[test]
    fn test_equal_predicates_compare_equal() {
        assert_eq!(
            on(Platform::Linux).specificity_cmp(&on(Platform::Linux)),
            Some(Ordering::Equal)
        );
    }

    #[test]
    fn test_a_value_set_contains_its_own_subset() {
        let unix = TargetPredicate {
            os: Some(vec![Platform::Linux, Platform::MacOs]),
            ..TargetPredicate::any()
        };
        assert_eq!(
            on(Platform::Linux).specificity_cmp(&unix),
            Some(Ordering::Greater)
        );
    }
}
