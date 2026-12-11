//! What a manifest declares — the ports themselves, and reading them.
//!
//! R1 lives here: every value a `when` names is turned into a typed axis
//! value or refused, and a feature it requires must be one `[features]`
//! declares. A typo in either would otherwise produce a port that is
//! simply never active, which is the failure the whole module exists to
//! make impossible.
//!
//! Entry/exit: pure over the manifest — nothing here touches the disk
//! except [`Port::file_for`], which answers "does this port have that
//! module" for the resolver.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};

use axle_common::target::{axis, Arch, Platform, TargetPredicate};

use crate::layout;
use crate::manifest::{Manifest, OneOrMany, PortSection, WhenSection};

/// A declared backend: when it applies, and where its code lives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Port {
    /// The `[port.<name>]` key — what a diagnostic calls it.
    pub name: String,
    /// The condition under which this port is the active one.
    pub when: TargetPredicate,
    /// Directory names carrying this port's code, at any depth.
    pub dirs: Vec<String>,
}

/// Every port a crate declares, and the features it knows about.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PortTable {
    /// Ports in declaration order made deterministic (sorted by name).
    ///
    /// Visible to this module's siblings — [`select`](super::select) and
    /// [`audit`](super::audit) — and to nothing else: the invariant that
    /// the list is sorted and R1-checked is this file's to keep, and a
    /// caller outside reads it through [`ports`](Self::ports).
    pub(super) ports: Vec<Port>,
}

/// One port's half of a surface disagreement (R9).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SurfaceGap {
    /// The port whose implementation is missing something.
    pub port: String,
    /// That port's file for the seam.
    pub file: PathBuf,
    /// Each name it does not declare, and the ports that do.
    pub missing: Vec<(String, Vec<String>)>,
}

/// A port table that does not describe a buildable project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PortError {
    /// R1 — a `when` names a value no axis has.
    UnknownAxisValue {
        port: String,
        axis: &'static str,
        value: String,
        valid: Vec<String>,
    },
    /// R1 — a `when` axis lists no value (`os = []`): no target satisfies it,
    /// so the port could never apply.
    EmptyAxis { port: String, axis: &'static str },
    /// R1 — a `when` requires a feature the manifest never declared.
    UndeclaredFeature { port: String, feature: String },
    /// R1 — a port carries no directory, so nothing could ever select it.
    NoDirectories { port: String },
    /// R1 — a `dirs` entry is not one plain directory name: it is absolute,
    /// climbs with `..`, or holds a separator, so it could name a place
    /// outside the crate's source root.
    DirectoryEscapes { port: String, dir: String },
    /// R2 — a target the project promises to serve has no port.
    NoPortForTarget { target: String, ports: Vec<String> },
    /// A `[package] targets` entry naming no target this compiler has.
    /// Refused rather than skipped: a promise nobody can ask for is a
    /// promise nothing checks, and a typo would read as one kept.
    UnknownTarget { target: String, valid: Vec<String> },
    /// R3 — two ports apply and neither is narrower than the other.
    AmbiguousPorts {
        target: String,
        first: String,
        second: String,
    },
    /// R7 — a declared directory exists nowhere under the source root.
    UnusedDirectory { port: String, dir: String },
    /// R9 — two ports implement one seam with different surfaces.
    ///
    /// One error for the seam, not one per port: the disagreement is
    /// symmetric, and a reader shown only half of it is told `win32` is
    /// missing `freqHz` when what they wanted to know is that `x11` is
    /// missing `frequency`. Which of the two shapes is the right one is
    /// the author's answer, not the compiler's.
    SeamSurfaceGap {
        /// The seam, as a reader wrote it.
        module: String,
        /// One entry per port that is missing something.
        gaps: Vec<SurfaceGap>,
    },
    /// R8 — a seam one port implements and another does not.
    IncompletePort {
        port: String,
        module: String,
        provided_by: Vec<String>,
        /// Where this port could carry it — one file per directory it
        /// declares. Carried on the error, not left to the reader: this
        /// is the refusal an author meets *first*, and a message that
        /// names a hole without naming the fix sends them to `axle ports`
        /// to learn what it already knows.
        candidates: Vec<PathBuf>,
    },
}

impl PortTable {
    /// Read the `[port.*]` table, checking every value it names (R1).
    ///
    /// A feature named in a `when` must be declared in `[features]`: a
    /// typo there would otherwise produce a port that is simply never
    /// active, which is the failure this whole module exists to make
    /// impossible.
    pub fn from_manifest(manifest: &Manifest) -> Result<PortTable, PortError> {
        let declared: BTreeSet<&String> = manifest.features.keys().collect();
        let mut ports = Vec::with_capacity(manifest.port.len());
        for (name, section) in &manifest.port {
            ports.push(port_from_section(name, section, &declared)?);
        }
        ports.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(PortTable { ports })
    }

    /// Whether this crate declares no port at all — in which case no
    /// directory belongs to one and resolution is what it always was.
    pub fn is_empty(&self) -> bool {
        self.ports.is_empty()
    }

    /// Every declared port, by name.
    pub fn ports(&self) -> &[Port] {
        &self.ports
    }
}

impl Port {
    /// This port's file for the module `<parent>/<stem>`, if it has one.
    ///
    /// A port with several directories may not have two files of one
    /// name: which one compiled would depend on the order they were
    /// written in the manifest, so the caller is told instead.
    pub fn file_for(
        &self,
        parent: &Path,
        stem: &str,
    ) -> Result<Option<PathBuf>, (PathBuf, PathBuf)> {
        let mut found: Option<PathBuf> = None;
        for dir in &self.dirs {
            let candidate = parent
                .join(dir)
                .join(format!("{stem}.{}", layout::AXLE_EXT));
            if !candidate.is_file() {
                continue;
            }
            if let Some(first) = found {
                return Err((first, candidate));
            }
            found = Some(candidate);
        }
        Ok(found)
    }
}

/// Convert one `[port.<name>]` section, checking every value (R1).
fn port_from_section(
    name: &str,
    section: &PortSection,
    declared_features: &BTreeSet<&String>,
) -> Result<Port, PortError> {
    if section.dirs.is_empty() {
        return Err(PortError::NoDirectories {
            port: name.to_string(),
        });
    }
    if let Some(dir) = section
        .dirs
        .iter()
        .find(|dir| !is_plain_directory_name(dir))
    {
        return Err(PortError::DirectoryEscapes {
            port: name.to_string(),
            dir: dir.clone(),
        });
    }
    Ok(Port {
        name: name.to_string(),
        when: predicate_from_section(name, &section.when, declared_features)?,
        dirs: section.dirs.clone(),
    })
}

/// Whether `dir` is exactly one ordinary path component. `Path::join` replaces
/// its base with an absolute argument and `..` climbs out of the source root,
/// so anything else would let a manifest point the compiler at any directory.
///
/// Both separators are refused by spelling, not only by the host's component
/// rules: `a\b` is one component on a Unix host and two on Windows, and a
/// manifest must mean the same thing on both.
pub(super) fn is_plain_directory_name(dir: &str) -> bool {
    let mut components = Path::new(dir).components();
    let one_normal_component = matches!(
        (components.next(), components.next()),
        (Some(Component::Normal(_)), None)
    );
    one_normal_component && !dir.contains(['/', '\\'])
}

/// Convert a `when = { … }` table, naming the first value that is not an
/// axis value or a declared feature.
fn predicate_from_section(
    port: &str,
    when: &WhenSection,
    declared_features: &BTreeSet<&String>,
) -> Result<TargetPredicate, PortError> {
    let os = parse_axis(port, axis::OS, &when.os, Platform::parse, Platform::names)?;
    let arch = parse_axis(port, axis::ARCH, &when.arch, Arch::parse, Arch::names)?;

    let features = when
        .feature
        .clone()
        .map(OneOrMany::into_vec)
        .unwrap_or_default();
    for feature in &features {
        if !declared_features.contains(feature) {
            return Err(PortError::UndeclaredFeature {
                port: port.to_string(),
                feature: feature.clone(),
            });
        }
    }
    Ok(TargetPredicate { os, arch, features })
}

/// One axis of a `when` table: absent stays absent, present is parsed
/// value by value so the error names the one that is wrong.
fn parse_axis<T>(
    port: &str,
    axis: &'static str,
    written: &Option<OneOrMany>,
    parse: fn(&str) -> Option<T>,
    valid: fn() -> Vec<&'static str>,
) -> Result<Option<Vec<T>>, PortError> {
    let Some(written) = written.clone() else {
        return Ok(None);
    };
    let words = written.into_vec();
    if words.is_empty() {
        return Err(PortError::EmptyAxis {
            port: port.to_string(),
            axis,
        });
    }
    let mut values = Vec::new();
    for word in words {
        match parse(&word) {
            Some(v) => values.push(v),
            None => {
                return Err(PortError::UnknownAxisValue {
                    port: port.to_string(),
                    axis,
                    value: word,
                    valid: valid().into_iter().map(str::to_string).collect(),
                })
            }
        }
    }
    Ok(Some(values))
}

/// The features a build has enabled: `declared`'s defaults, overridden by
/// `requested`.
///
/// `declared` bounds the answer — a requested name the crate does not
/// declare enables nothing, being a name from another crate's vocabulary.
/// Takes the declarations rather than the `Manifest`, because the
/// workspace loader settles a crate's features once the whole graph is
/// walked, long after the file was put down.
pub fn fold_features(
    declared: &BTreeMap<String, bool>,
    requested: &BTreeMap<String, bool>,
) -> BTreeSet<String> {
    declared
        .iter()
        .filter(|(name, default)| requested.get(*name).copied().unwrap_or(**default))
        .map(|(name, _)| name.clone())
        .collect()
}

#[cfg(test)]
impl PortTable {
    /// A table built straight from ports, for tests that are about
    /// resolution rather than about reading a manifest.
    pub(crate) fn from_ports_for_tests(mut ports: Vec<Port>) -> Self {
        ports.sort_by(|a, b| a.name.cmp(&b.name));
        PortTable { ports }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ports::testing::{section, table};

    #[test]
    fn test_from_manifest_reads_a_two_port_table() {
        let m = table(vec![
            ("win32", section("windows", &["win32"])),
            ("x11", section("linux", &["x11", "posix"])),
        ]);
        let t = PortTable::from_manifest(&m).expect("valid table");
        assert_eq!(t.ports().len(), 2);
        assert_eq!(t.ports()[0].name, "win32");
        assert_eq!(t.ports()[1].dirs, vec!["x11", "posix"]);
    }

    #[test]
    fn test_from_manifest_rejects_an_unknown_axis_value() {
        let m = table(vec![("x11", section("linex", &["x11"]))]);
        match PortTable::from_manifest(&m) {
            Err(PortError::UnknownAxisValue {
                port, axis, value, ..
            }) => {
                assert_eq!(
                    (port.as_str(), axis, value.as_str()),
                    ("x11", "os", "linex")
                );
            }
            other => panic!("expected UnknownAxisValue, got {other:?}"),
        }
    }

    #[test]
    fn test_from_manifest_rejects_an_axis_that_lists_no_value() {
        let mut s = section("linux", &["x11"]);
        s.when.os = Some(OneOrMany::Many(Vec::new()));
        let m = table(vec![("x11", s)]);
        assert_eq!(
            PortTable::from_manifest(&m),
            Err(PortError::EmptyAxis {
                port: "x11".to_string(),
                axis: "os",
            })
        );
    }

    #[test]
    fn test_from_manifest_rejects_an_undeclared_feature() {
        let mut s = section("linux", &["wayland"]);
        s.when.feature = Some(OneOrMany::One("wayland".into()));
        let m = table(vec![("wayland", s)]);
        assert!(matches!(
            PortTable::from_manifest(&m),
            Err(PortError::UndeclaredFeature { .. })
        ));
    }

    #[test]
    fn test_from_manifest_rejects_a_port_with_no_directory() {
        let m = table(vec![("empty", section("linux", &[]))]);
        assert!(matches!(
            PortTable::from_manifest(&m),
            Err(PortError::NoDirectories { .. })
        ));
    }

    #[test]
    fn test_from_manifest_rejects_a_directory_that_escapes_the_source_root() {
        for escaping in ["../outside", "/etc", "a/b", "a\\b", "win32/", "..", "."] {
            let m = table(vec![("x11", section("linux", &[escaping]))]);
            assert!(
                matches!(
                    PortTable::from_manifest(&m),
                    Err(PortError::DirectoryEscapes { .. })
                ),
                "`{escaping}` must be refused"
            );
        }
    }
}
