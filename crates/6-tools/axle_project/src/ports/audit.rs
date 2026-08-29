//! What a port table promises, checked against the disk.
//!
//! R7 and R8: a declared directory that exists nowhere, and a seam one
//! port implements while another does not. Neither needs a build for the
//! other target — both compare files each port provides — so a Windows
//! box says what the Linux port is missing.
//!
//! Entry/exit: reads directory entries and probes `is_file`; failures
//! surface as [`PortError`] data, never printed here.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use super::table::{Port, PortError, PortTable};

impl PortTable {
    /// R7 — every declared directory must exist somewhere under `root`.
    ///
    /// A `dirs` entry matching nothing is either a typo or configuration
    /// left behind by a rename, and both make a port silently smaller
    /// than it reads.
    pub fn unused_directories(&self, root: &Path) -> Vec<PortError> {
        let present = directory_names(root);
        self.ports
            .iter()
            .flat_map(|p| {
                p.dirs
                    .iter()
                    .filter(|d| !present.contains(*d))
                    .map(move |d| PortError::UnusedDirectory {
                        port: p.name.clone(),
                        dir: d.clone(),
                    })
            })
            .collect()
    }

    /// R8 — a seam one port implements and another does not.
    ///
    /// `seams` are the module paths portable code reaches through a port,
    /// as `(parent directory, module stem)` — collected by the resolver,
    /// because *a seam is exactly a path that code outside every port
    /// directory imports*. That definition is what keeps a port's private
    /// helper out of the comparison: nothing above the seam names it, so
    /// no other port owes one.
    ///
    /// The check needs no build for the other target — it compares the
    /// files each port provides on disk. `axle check` on a Windows box
    /// says what the Linux port is missing.
    pub fn missing_seam_files(&self, seams: &BTreeSet<(PathBuf, String)>) -> Vec<PortError> {
        self.seam_coverage(seams)
            .into_iter()
            .filter(|row| !row.answered_by.is_empty())
            .flat_map(|row| {
                let provided_by = row.answered_by.clone();
                row.missing_from
                    .into_iter()
                    .map(move |gap| PortError::IncompletePort {
                        port: gap.port,
                        module: row.module.clone(),
                        provided_by: provided_by.clone(),
                        candidates: gap.candidates,
                    })
            })
            .collect()
    }

    /// Which ports answer each seam, and where the ones that do not could
    /// carry it.
    ///
    /// The reading [`missing_seam_files`](Self::missing_seam_files) turns
    /// into refusals, and the one `axle ports` prints as a table. One
    /// producer for both: a listing that probed the disk on its own could
    /// show a port as complete on the same tree the build refuses.
    pub fn seam_coverage(&self, seams: &BTreeSet<(PathBuf, String)>) -> Vec<SeamCoverage> {
        seams
            .iter()
            .map(|(parent, stem)| {
                let mut answered_by = Vec::new();
                let mut missing_from = Vec::new();
                for port in &self.ports {
                    match port_file(port, parent, stem) {
                        Some(_) => answered_by.push(port.name.clone()),
                        None => missing_from.push(SeamGap {
                            port: port.name.clone(),
                            candidates: port
                                .dirs
                                .iter()
                                .map(|dir| {
                                    parent
                                        .join(dir)
                                        .join(format!("{stem}.{}", crate::layout::AXLE_EXT))
                                })
                                .collect(),
                        }),
                    }
                }
                SeamCoverage {
                    module: module_label(parent, stem),
                    answered_by,
                    missing_from,
                }
            })
            .collect()
    }
}

/// One seam, and which ports answer it.
#[derive(Debug, Clone)]
pub struct SeamCoverage {
    /// The module path as a reader wrote it — `platform::sys_clock`.
    pub module: String,
    /// Ports that have a file for it, in table order.
    pub answered_by: Vec<String>,
    /// Ports that do not, each with the files it could be.
    pub missing_from: Vec<SeamGap>,
}

/// A port that does not answer a seam, and where it could.
///
/// Several candidates because a port has several directories, and which
/// one is right is the author's knowledge, not the compiler's: a clock
/// belongs beside the other POSIX code and a blit beside the other X11
/// code, and nothing in the manifest says which is which.
#[derive(Debug, Clone)]
pub struct SeamGap {
    /// The port with the hole.
    pub port: String,
    /// One file per directory that port declares.
    pub candidates: Vec<PathBuf>,
}

/// The first file a port provides for `<parent>/<stem>`, ignoring the
/// two-directories case that [`Port::file_for`] reports — this is the
/// completeness question, which only asks *whether* the port has one.
pub(super) fn port_file(port: &Port, parent: &Path, stem: &str) -> Option<PathBuf> {
    port.dirs
        .iter()
        .map(|dir| {
            parent
                .join(dir)
                .join(format!("{stem}.{}", crate::layout::AXLE_EXT))
        })
        .find(|p| p.is_file())
}

/// The module path a reader wrote, for the diagnostic.
pub(super) fn module_label(parent: &Path, stem: &str) -> String {
    match parent.file_name() {
        Some(name) => format!("{}::{stem}", name.to_string_lossy()),
        None => stem.to_string(),
    }
}

/// Every directory name appearing anywhere under `root`.
fn directory_names(root: &Path) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    walk_dirs(root, &mut names);
    names
}

fn walk_dirs(dir: &Path, out: &mut BTreeSet<String>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        if let Some(name) = path.file_name() {
            out.insert(name.to_string_lossy().into_owned());
        }
        walk_dirs(&path, out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ports::testing::{section, table};

    /// A scratch tree, so the two disk-reading checks have a disk.
    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("axle_ports_{}_{}", std::process::id(), tag));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create scratch");
        dir
    }

    fn touch(path: &Path) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("create parent");
        }
        std::fs::write(
            path,
            "// module
",
        )
        .expect("write module");
    }

    #[test]
    fn test_unused_directories_names_a_dir_that_exists_nowhere() {
        let root = scratch("r7");
        std::fs::create_dir_all(root.join("platform/x11")).expect("create x11");
        let m = table(vec![("x11", section("linux", &["x11", "alsa"]))]);
        let t = PortTable::from_manifest(&m).expect("valid");

        match t.unused_directories(&root).as_slice() {
            [PortError::UnusedDirectory { port, dir }] => {
                assert_eq!((port.as_str(), dir.as_str()), ("x11", "alsa"));
            }
            other => panic!("expected one UnusedDirectory, got {other:?}"),
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn test_unused_directories_is_silent_when_every_dir_exists() {
        let root = scratch("r7_ok");
        std::fs::create_dir_all(root.join("platform/x11")).expect("create x11");
        std::fs::create_dir_all(root.join("audio/alsa")).expect("create alsa");
        let m = table(vec![("x11", section("linux", &["x11", "alsa"]))]);
        let t = PortTable::from_manifest(&m).expect("valid");

        assert!(t.unused_directories(&root).is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn test_missing_seam_files_reports_the_port_without_the_file() {
        let root = scratch("r8");
        touch(&root.join("platform/win32/sys_audio.axle"));
        std::fs::create_dir_all(root.join("platform/x11")).expect("create x11");
        let m = table(vec![
            ("win32", section("windows", &["win32"])),
            ("x11", section("linux", &["x11"])),
        ]);
        let t = PortTable::from_manifest(&m).expect("valid");
        let seams: BTreeSet<(PathBuf, String)> = [(root.join("platform"), "sys_audio".to_string())]
            .into_iter()
            .collect();

        match t.missing_seam_files(&seams).as_slice() {
            [PortError::IncompletePort {
                port,
                module,
                provided_by,
                candidates,
            }] => {
                assert_eq!(port, "x11");
                assert_eq!(module, "platform::sys_audio");
                assert_eq!(provided_by, &vec!["win32".to_string()]);
                assert_eq!(
                    candidates.len(),
                    1,
                    "the refusal names where the hole could be filled,                      one file per directory the port declares"
                );
            }
            other => panic!("expected one IncompletePort, got {other:?}"),
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn test_missing_seam_files_is_silent_when_every_port_answers() {
        let root = scratch("r8_ok");
        touch(&root.join("platform/win32/sys_audio.axle"));
        touch(&root.join("platform/x11/sys_audio.axle"));
        let m = table(vec![
            ("win32", section("windows", &["win32"])),
            ("x11", section("linux", &["x11"])),
        ]);
        let t = PortTable::from_manifest(&m).expect("valid");
        let seams: BTreeSet<(PathBuf, String)> = [(root.join("platform"), "sys_audio".to_string())]
            .into_iter()
            .collect();

        assert!(t.missing_seam_files(&seams).is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn test_missing_seam_files_ignores_a_path_no_port_has() {
        let root = scratch("r8_none");
        std::fs::create_dir_all(root.join("platform/win32")).expect("create win32");
        std::fs::create_dir_all(root.join("platform/x11")).expect("create x11");
        let m = table(vec![
            ("win32", section("windows", &["win32"])),
            ("x11", section("linux", &["x11"])),
        ]);
        let t = PortTable::from_manifest(&m).expect("valid");
        let seams: BTreeSet<(PathBuf, String)> = [(root.join("platform"), "sys_ghost".to_string())]
            .into_iter()
            .collect();

        assert!(t.missing_seam_files(&seams).is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The reading `axle ports` prints and the one R8 refuses on come
    /// from one function, so a listing cannot show a port as complete on
    /// a tree the build rejects. This asserts the shape the listing
    /// needs: who answers, who does not, and where the hole could go.
    #[test]
    fn test_seam_coverage_names_the_answering_ports_and_the_gaps() {
        let root = scratch("coverage");
        touch(&root.join("platform/win32/sys_audio.axle"));
        std::fs::create_dir_all(root.join("platform/x11")).expect("create x11");
        let m = table(vec![
            ("win32", section("windows", &["win32"])),
            ("x11", section("linux", &["x11", "alsa"])),
        ]);
        let t = PortTable::from_manifest(&m).expect("valid");
        let seams: BTreeSet<(PathBuf, String)> = [(root.join("platform"), "sys_audio".to_string())]
            .into_iter()
            .collect();

        let rows = t.seam_coverage(&seams);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].module, "platform::sys_audio");
        assert_eq!(rows[0].answered_by, vec!["win32".to_string()]);
        assert_eq!(rows[0].missing_from.len(), 1);
        assert_eq!(rows[0].missing_from[0].port, "x11");
        assert_eq!(
            rows[0].missing_from[0].candidates.len(),
            2,
            "one candidate per directory the port declares"
        );

        // And the refusal is derived from exactly this.
        assert_eq!(t.missing_seam_files(&seams).len(), 1);

        let _ = std::fs::remove_dir_all(&root);
    }
}
