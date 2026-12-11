//! When something applies: a predicate over the target axes.
//!
//! [`TargetPredicate`] is how a project says *when* something applies: a
//! port in `axle.toml`, a `@target(…)` on a declaration. Its grammar is
//! deliberately tiny: a value set per axis, and a set of required features.
//! **No negation, no `any` / `all`, no nesting.**
//!
//! Every predicate is therefore a rectangle in the axis product space, so
//! "does A cover B", "do A and B overlap" and "is A narrower than B" are all
//! decidable by set containment. Free boolean algebra has none of those
//! properties, and without them a compiler cannot tell a project that one of
//! its ports has a hole.

use std::cmp::Ordering;
use std::fmt::{self, Display, Formatter};

use crate::target::{Arch, Platform, TargetFacts};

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
            Some(set) => set.contains(&facts.target.os),
        };
        let arch_ok = match &self.arch {
            None => true,
            Some(set) => set.contains(&facts.target.arch),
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::target::Target;

    fn facts(os: Platform, arch: Arch, features: &[&str]) -> TargetFacts {
        TargetFacts::from(Target { os, arch })
            .with_features(features.iter().map(|s| (*s).to_string()).collect())
    }

    fn on(os: Platform) -> TargetPredicate {
        TargetPredicate {
            os: Some(vec![os]),
            ..TargetPredicate::any()
        }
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
