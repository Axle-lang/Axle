//! Which port a build compiles — the one-active-port invariant.
//!
//! R2 and R3 live here. `active` answers for the target being built;
//! `coverage` asks the same question of every target the crate
//! *promises*, which is the only way a project learns it has a hole
//! before someone with that machine finds it.
//!
//! Both refuse rather than break a tie: two ports that overlap with
//! neither narrower than the other have no reason to prefer either, and
//! a rule that picked one would make which code compiles depend on a
//! declaration order nobody wrote down.
//!
//! Entry/exit: pure over the table and the build's facts; no disk.

use std::cmp::Ordering;
use std::collections::BTreeSet;
use std::path::Path;

use axle_common::target::TargetFacts;

use super::table::{is_plain_directory_name, Port, PortError, PortTable};
use crate::manifest::Manifest;

impl PortTable {
    /// The one port active for `facts` (R2, R3), or `None` when the crate
    /// declares no port at all.
    ///
    /// A crate that *does* declare ports and covers none of a target is
    /// an error rather than a silent absence: it has said which backends
    /// exist, and the build asked for one that is not among them.
    pub fn active(&self, facts: &TargetFacts) -> Result<Option<&Port>, PortError> {
        Ok(self.active_index(facts)?.map(|i| &self.ports()[i]))
    }

    /// The same answer as a position, which is what [`ActivePorts`]
    /// stores: a port is identified by where it sits in the table, so the
    /// selection is never re-derived from a name two ports could share.
    pub(super) fn active_index(&self, facts: &TargetFacts) -> Result<Option<usize>, PortError> {
        if self.ports.is_empty() {
            return Ok(None);
        }
        let Some(best) = self.most_specific(facts)? else {
            return Err(PortError::NoPortForTarget {
                target: facts.triple().to_string(),
                ports: self.ports.iter().map(|p| p.name.clone()).collect(),
            });
        };
        Ok(Some(best))
    }

    /// R2 / R3 for every target the crate **promises** (`[package]
    /// targets`), not only the one being built.
    ///
    /// The build's own target is checked by [`active`](Self::active) on
    /// the way to compiling it; that says nothing about the others. A
    /// project that promises Linux and whose ports all pin Windows has a
    /// hole, and a predicate that is a rectangle makes the hole decidable
    /// without building anything.
    pub fn coverage(&self, promised: &[TargetFacts]) -> Vec<PortError> {
        promised
            .iter()
            .filter_map(|facts| self.active(facts).err())
            .collect()
    }

    /// The narrowest port whose `when` holds, or `None` when none does.
    ///
    /// Two that overlap with neither containing the other is R3: there is
    /// no reason to prefer either, and a rule that picked one would make
    /// the answer depend on a declaration order nobody wrote down.
    fn most_specific(&self, facts: &TargetFacts) -> Result<Option<usize>, PortError> {
        let mut best: Option<usize> = None;
        for (i, candidate) in self.ports.iter().enumerate() {
            if !candidate.when.holds(facts) {
                continue;
            }
            let Some(current) = best else {
                best = Some(i);
                continue;
            };
            match candidate.when.specificity_cmp(&self.ports[current].when) {
                Some(Ordering::Greater) => best = Some(i),
                Some(Ordering::Less) => {}
                Some(Ordering::Equal) | None => {
                    return Err(PortError::AmbiguousPorts {
                        target: facts.triple().to_string(),
                        first: self.ports[current].name.clone(),
                        second: candidate.name.clone(),
                    })
                }
            }
        }
        Ok(best)
    }
}

/// A port table with its one active port already chosen.
///
/// The pair travels together everywhere below the manifest — the
/// resolver needs the active port to answer a path, and the whole table
/// to say who *does* implement one it cannot. Bundling them means the
/// selection (and its R2 / R3 refusals) happens once, at the top, rather
/// than at every `use`.
#[derive(Debug, Clone, Default)]
pub struct ActivePorts {
    table: PortTable,
    active: Option<usize>,
    /// Every port directory name in the table, folded once: the two
    /// path tests below ask about one component at a time, and a scan
    /// of the table per component is a scan per file for a caller that
    /// walks a tree.
    dirs: BTreeSet<String>,
}

impl ActivePorts {
    /// Choose the one port active for `facts`, or fail with R2 / R3.
    pub fn select(table: PortTable, facts: &TargetFacts) -> Result<Self, PortError> {
        let active = table.active_index(facts)?;
        let dirs = table
            .ports()
            .iter()
            .flat_map(|p| p.dirs.iter().cloned())
            .collect();
        Ok(Self {
            table,
            active,
            dirs,
        })
    }

    /// A selection that compiles **no** port yet still knows every port
    /// directory a manifest names, so [`excludes`](Self::excludes) drops all of
    /// them.
    ///
    /// For a crate whose table cannot be resolved: folding every backend into
    /// one namespace declares each class once per port, while dropping them all
    /// leaves a missing seam the build reports against the manifest. Entries
    /// that are not one plain name are skipped; they never name a directory.
    pub fn excluding_every_port(manifest: &Manifest) -> Self {
        let dirs = manifest
            .port
            .values()
            .flat_map(|section| section.dirs.iter())
            .filter(|dir| is_plain_directory_name(dir))
            .cloned()
            .collect();
        Self {
            table: PortTable::default(),
            active: None,
            dirs,
        }
    }

    /// Every declared port.
    pub fn table(&self) -> &PortTable {
        &self.table
    }

    /// The port this build compiles, or `None` when none is declared.
    pub fn active(&self) -> Option<&Port> {
        self.active.map(|i| &self.table.ports()[i])
    }

    /// Whether this crate declares no port — in which case no directory
    /// belongs to one.
    pub fn is_empty(&self) -> bool {
        self.table.is_empty()
    }

    /// Whether `name` is a directory of any declared port.
    ///
    /// Used to tell a seam from a port-private helper: a path imported
    /// from *inside* a port directory is that port's own business, and
    /// no other port owes one.
    pub fn is_port_directory(&self, name: &str) -> bool {
        self.dirs.contains(name)
    }

    /// Whether `dir` lies inside a port directory.
    pub fn inside_a_port(&self, dir: &Path) -> bool {
        dir.components().any(|c| {
            c.as_os_str()
                .to_str()
                .is_some_and(|name| self.is_port_directory(name))
        })
    }

    /// Whether `path` lies in a directory of a port this build does
    /// **not** compile.
    ///
    /// A caller that enumerates a crate's files rather than walking its
    /// imports — the LSP's unit over a dependency tree — asks this: the
    /// closure from an entry can only reach the active port, but a
    /// directory walk reaches every one, and folding two ports into one
    /// namespace declares each class twice.
    ///
    /// A directory shared by two ports is not silent while one of them
    /// is active: the test is on the name against the active port's own
    /// list, not on which port declared it first.
    pub fn excludes(&self, path: &Path) -> bool {
        let active_dirs = self.active().map(|p| p.dirs.as_slice()).unwrap_or(&[]);
        path.components().any(|c| {
            c.as_os_str().to_str().is_some_and(|name| {
                self.is_port_directory(name) && !active_dirs.iter().any(|d| d == name)
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use axle_common::target::{Arch, Platform, Target};

    use super::*;
    use crate::manifest::OneOrMany;
    use crate::ports::testing::{linux, section, table};

    #[test]
    fn test_active_picks_the_port_whose_condition_holds() {
        let m = table(vec![
            ("win32", section("windows", &["win32"])),
            ("x11", section("linux", &["x11"])),
        ]);
        let t = PortTable::from_manifest(&m).expect("valid");
        let active = t.active(&linux()).expect("resolves").expect("some");
        assert_eq!(active.name, "x11");
    }

    #[test]
    fn test_active_refuses_a_target_no_port_covers() {
        let m = table(vec![("win32", section("windows", &["win32"]))]);
        let t = PortTable::from_manifest(&m).expect("valid");
        assert!(matches!(
            t.active(&linux()),
            Err(PortError::NoPortForTarget { .. })
        ));
    }

    #[test]
    fn test_active_refuses_two_equally_specific_ports() {
        let m = table(vec![
            ("x11", section("linux", &["x11"])),
            ("xcb", section("linux", &["xcb"])),
        ]);
        let t = PortTable::from_manifest(&m).expect("valid");
        assert!(matches!(
            t.active(&linux()),
            Err(PortError::AmbiguousPorts { .. })
        ));
    }

    #[test]
    fn test_active_prefers_the_narrower_of_two_overlapping_ports() {
        let mut wayland = section("linux", &["wayland"]);
        wayland.when.feature = Some(OneOrMany::One("wayland".into()));
        let mut m = table(vec![
            ("x11", section("linux", &["x11"])),
            ("wayland", wayland),
        ]);
        m.features.insert("wayland".into(), false);
        let t = PortTable::from_manifest(&m).expect("valid");

        let plain = t.active(&linux()).expect("ok").expect("some");
        assert_eq!(plain.name, "x11", "without the feature, the plain port");

        let on = linux().with_features(["wayland".to_string()].into_iter().collect());
        let gated = t.active(&on).expect("ok").expect("some");
        assert_eq!(gated.name, "wayland", "with it, the narrower one");
    }

    #[test]
    fn test_active_of_an_empty_table_is_none_rather_than_an_error() {
        let t = PortTable::default();
        assert_eq!(t.active(&linux()).expect("ok"), None);
    }

    #[test]
    fn test_coverage_reports_a_promised_target_no_port_serves() {
        let m = table(vec![("win32", section("windows", &["win32"]))]);
        let t = PortTable::from_manifest(&m).expect("valid");

        match t.coverage(&[linux()]).as_slice() {
            [PortError::NoPortForTarget { target, .. }] => {
                assert_eq!(target, "x86_64-unknown-linux-gnu");
            }
            other => panic!("expected one NoPortForTarget, got {other:?}"),
        }
    }

    #[test]
    fn test_coverage_is_silent_when_every_promise_has_a_port() {
        let m = table(vec![
            ("win32", section("windows", &["win32"])),
            ("x11", section("linux", &["x11"])),
        ]);
        let t = PortTable::from_manifest(&m).expect("valid");
        let promised = [
            linux(),
            TargetFacts::from(Target {
                os: Platform::Windows,
                arch: Arch::X86_64,
            }),
        ];
        assert!(t.coverage(&promised).is_empty());
    }

    #[test]
    fn test_excludes_drops_only_the_silent_ports_directories() {
        let m = table(vec![
            ("win32", section("windows", &["win32", "shared"])),
            ("x11", section("linux", &["x11", "shared"])),
        ]);
        let t = PortTable::from_manifest(&m).expect("valid");
        let active = ActivePorts::select(t, &linux()).expect("one active port");

        assert!(active.excludes(Path::new("src/sys/win32/screen.axle")));
        assert!(!active.excludes(Path::new("src/sys/x11/screen.axle")));
        assert!(
            !active.excludes(Path::new("src/sys/shared/screen.axle")),
            "a directory the active port also declares is not silent"
        );
        assert!(!active.excludes(Path::new("src/core/timer.axle")));
    }

    #[test]
    fn test_excluding_every_port_keeps_only_plain_directory_names() {
        let m = table(vec![(
            "p",
            section("windows", &[".", "..", "a\\b", "a/b", "win32/", "win32"]),
        )]);
        let every = ActivePorts::excluding_every_port(&m);

        assert!(every.is_port_directory("win32"));
        for rejected in [".", "..", "a\\b", "a/b", "win32/"] {
            assert!(
                !every.is_port_directory(rejected),
                "{rejected:?} is not one plain name"
            );
        }
    }

    #[test]
    fn test_excludes_drops_nothing_without_a_port_table() {
        let none = ActivePorts::default();
        assert!(!none.excludes(Path::new("src/probes/linux/scan.axle")));
    }
}
