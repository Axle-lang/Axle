//! Resolving one module path against the active port.
//!
//! A module path names a *capability*, not a file. Most capabilities have
//! one implementation and live in one file; the ones that sit on an OS
//! have one per port, and the path must not change depending on which is
//! being compiled — otherwise every portable caller of a seam would carry
//! a backend in its own imports, and "is this file portable" would stop
//! being answerable by reading it.
//!
//! So `use crate::platform::sys_clock::SysClock;` resolves to
//!
//!   * `sys_clock.axle` directly under `platform` — one implementation,
//!     every target; or
//!   * `<dir>/sys_clock.axle` under `platform` for a `<dir>` of the **active
//!     port**, which [`ports`](crate::ports) has already reduced to
//!     exactly one.
//!
//! # The three failures, and why none of them is a fallback
//!
//! A rule that quietly picked the port's file when the portable one is
//! absent would also quietly resolve to *nothing* when both are absent,
//! and a missing backend would surface as "unknown type `SysClock`" a
//! hundred lines from its cause. All three holes are closed here:
//!
//!   * **R4** both a portable file and a port file. Not a precedence
//!     rule: which one compiles would depend on the target, and the
//!     portable one would be dead on exactly one of them.
//!   * **R5** two of the *same* port's directories answer. Which one
//!     compiled would depend on the order they were written in the
//!     manifest, which is not a decision anybody made.
//!   * **R6** the active port has none while another port does. The
//!     diagnostic names the ports that do have it and the directories
//!     this one could put it in.
//!
//! A path with no file and no port answering anywhere is not an error —
//! it is an ordinary non-local `use` (stdlib, cross-crate), and this
//! module answers `None` so the caller classifies it. That distinction is
//! why the scan across other ports runs only after both direct lookups
//! miss.
//!
//! Entry/exit: pure over the filesystem (`is_file` probes only);
//! failures surface as [`PortResolveError`] data, never printed here.

use std::path::{Path, PathBuf};

use super::audit;
use crate::layout;
use crate::ports::ActivePorts;

/// A module path that resolves to the wrong number of files.
#[derive(Debug, Clone)]
pub enum PortResolveError {
    /// R4 — a portable file and the active port both answer.
    Ambiguous {
        /// The portable implementation.
        portable: PathBuf,
        /// The port that also answers.
        port: String,
        /// Its file.
        in_port: PathBuf,
    },
    /// R5 — two directories of one port answer.
    AmbiguousWithinPort {
        /// The port whose directories disagree.
        port: String,
        /// The first file found.
        first: PathBuf,
        /// The second.
        second: PathBuf,
    },
    /// R6 — the active port has no implementation and another port does.
    Unsupported {
        /// The module path as written, in `::` form.
        module: String,
        /// The port being built for.
        port: String,
        /// The ports that *do* implement it.
        provided_by: Vec<String>,
        /// Where this port could put it — one file per declared
        /// directory. Which of them is right is the author's knowledge,
        /// not the compiler's: a clock belongs beside the other POSIX
        /// code and a blit beside the other X11 code, and nothing in the
        /// manifest says which is which.
        candidates: Vec<PathBuf>,
    },
}

/// The file a module path resolves to, or `None` when the path names no
/// local module.
///
/// `base` is the extension-less path the segments produced —
/// `<root>/platform/sys_clock` — so its parent is where a port directory
/// sits and its file name is the module's own.
///
/// # Errors
/// [`PortResolveError`] for each of R4, R5 and R6.
pub(crate) fn module_file(
    base: &Path,
    ports: &ActivePorts,
) -> Result<Option<PathBuf>, PortResolveError> {
    let portable = with_ext(base);
    let (Some(parent), Some(stem)) = (base.parent(), base.file_name()) else {
        // No parent directory means no port directory can sit beside it.
        return Ok(portable.is_file().then_some(portable));
    };
    let stem = stem.to_string_lossy().into_owned();

    let Some(port) = ports.active() else {
        return Ok(portable.is_file().then_some(portable));
    };

    let from_port = port.file_for(parent, &stem).map_err(|(first, second)| {
        PortResolveError::AmbiguousWithinPort {
            port: port.name.clone(),
            first,
            second,
        }
    })?;

    if portable.is_file() {
        return match from_port {
            Some(in_port) => Err(PortResolveError::Ambiguous {
                portable,
                port: port.name.clone(),
                in_port,
            }),
            None => Ok(Some(portable)),
        };
    }
    if from_port.is_some() {
        return Ok(from_port);
    }

    let provided_by: Vec<String> = ports
        .table()
        .ports()
        .iter()
        .filter(|p| p.name != port.name)
        .filter(|p| matches!(p.file_for(parent, &stem), Ok(Some(_))))
        .map(|p| p.name.clone())
        .collect();
    if provided_by.is_empty() {
        return Ok(None);
    }
    Err(PortResolveError::Unsupported {
        module: audit::module_label(parent, &stem),
        port: port.name.clone(),
        provided_by,
        candidates: port
            .dirs
            .iter()
            .map(|dir| {
                parent
                    .join(dir)
                    .join(format!("{stem}.{}", layout::AXLE_EXT))
            })
            .collect(),
    })
}

/// `base` with the source extension — the portable implementation's path.
fn with_ext(base: &Path) -> PathBuf {
    let mut p = base.to_path_buf();
    p.set_extension(layout::AXLE_EXT);
    p
}

#[cfg(test)]
mod tests {
    use std::{env, fs, process};

    use axle_common::target::{Arch, Platform, Target, TargetFacts, TargetPredicate};

    use super::*;
    use crate::ports::{Port, PortTable};

    fn scratch(tag: &str) -> PathBuf {
        let dir = env::temp_dir().join(format!("axle_port_resolve_{}_{}", process::id(), tag));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create scratch");
        dir
    }

    fn touch(path: &Path) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create parent");
        }
        fs::write(path, "// module\n").expect("write module");
    }

    fn port(name: &str, os: Platform, dirs: &[&str]) -> Port {
        Port {
            name: name.to_string(),
            when: TargetPredicate {
                os: Some(vec![os]),
                ..TargetPredicate::any()
            },
            dirs: dirs.iter().map(|d| (*d).to_string()).collect(),
        }
    }

    /// A selection whose active port is the one named.
    fn selection(ports: Vec<Port>, active: &str) -> ActivePorts {
        let table = PortTable::from_ports_for_tests(ports);
        let facts = table
            .ports()
            .iter()
            .find(|p| p.name == active)
            .and_then(|p| p.when.os.as_ref())
            .and_then(|set| set.first().copied())
            .map(|os| {
                TargetFacts::from(Target {
                    os,
                    arch: Arch::X86_64,
                })
            })
            .expect("the named port pins an os");
        ActivePorts::select(table, &facts).expect("one active port")
    }

    /// A selection with no port at all.
    fn no_ports() -> ActivePorts {
        ActivePorts::default()
    }

    #[test]
    fn test_module_file_portable_only_resolves_to_the_portable_file() {
        let root = scratch("portable");
        let base = root.join("platform").join("sys_clock");
        touch(&with_ext(&base));
        let ports = selection(vec![port("x11", Platform::Linux, &["x11"])], "x11");

        let got = module_file(&base, &ports).expect("resolves");
        assert_eq!(got, Some(with_ext(&base)));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn test_module_file_takes_the_active_ports_file() {
        let root = scratch("active");
        let base = root.join("platform").join("sys_clock");
        touch(&root.join("platform/win32/sys_clock.axle"));
        touch(&root.join("platform/posix/sys_clock.axle"));
        let ports = selection(
            vec![
                port("win32", Platform::Windows, &["win32"]),
                port("x11", Platform::Linux, &["x11", "posix"]),
            ],
            "x11",
        );

        let got = module_file(&base, &ports).expect("resolves");
        assert_eq!(got, Some(root.join("platform/posix/sys_clock.axle")));
        let _ = fs::remove_dir_all(&root);
    }

    /// R4 — a portable file the active port also answers for.
    #[test]
    fn test_module_file_portable_and_port_file_is_ambiguous() {
        let root = scratch("r4");
        let base = root.join("platform").join("sys_clock");
        touch(&with_ext(&base));
        touch(&root.join("platform/x11/sys_clock.axle"));
        let ports = selection(vec![port("x11", Platform::Linux, &["x11"])], "x11");

        assert!(matches!(
            module_file(&base, &ports),
            Err(PortResolveError::Ambiguous { .. })
        ));
        let _ = fs::remove_dir_all(&root);
    }

    /// R5 — two directories of one port answer, so which compiles would
    /// depend on the order they were written in.
    #[test]
    fn test_module_file_two_directories_of_one_port_is_ambiguous() {
        let root = scratch("r5");
        let base = root.join("platform").join("sys_clock");
        touch(&root.join("platform/x11/sys_clock.axle"));
        touch(&root.join("platform/posix/sys_clock.axle"));
        let ports = selection(vec![port("x11", Platform::Linux, &["x11", "posix"])], "x11");

        assert!(matches!(
            module_file(&base, &ports),
            Err(PortResolveError::AmbiguousWithinPort { .. })
        ));
        let _ = fs::remove_dir_all(&root);
    }

    /// R6 — the active port has none, another does. The message names the
    /// ports that do and the files this one could write.
    #[test]
    fn test_module_file_missing_from_the_active_port_names_who_has_it() {
        let root = scratch("r6");
        let base = root.join("platform").join("sys_audio");
        touch(&root.join("platform/win32/sys_audio.axle"));
        let ports = selection(
            vec![
                port("win32", Platform::Windows, &["win32"]),
                port("x11", Platform::Linux, &["x11", "alsa"]),
            ],
            "x11",
        );

        match module_file(&base, &ports) {
            Err(PortResolveError::Unsupported {
                module,
                port,
                provided_by,
                candidates,
            }) => {
                assert_eq!(module, "platform::sys_audio");
                assert_eq!(port, "x11");
                assert_eq!(provided_by, vec!["win32"]);
                assert_eq!(candidates.len(), 2, "one per declared directory");
            }
            other => panic!("expected Unsupported, got {other:?}"),
        }
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn test_module_file_no_file_anywhere_is_not_a_local_module() {
        let root = scratch("absent");
        let base = root.join("std").join("io");
        let ports = selection(vec![port("x11", Platform::Linux, &["x11"])], "x11");
        assert_eq!(module_file(&base, &ports).expect("no error"), None);
        let _ = fs::remove_dir_all(&root);
    }

    /// The trap this whole design closes: with no port declared, a
    /// directory called `linux` is an ordinary directory and nothing
    /// resolves through it.
    #[test]
    fn test_an_undeclared_directory_belongs_to_no_port() {
        let root = scratch("undeclared");
        let base = root.join("probes").join("scan");
        touch(&root.join("probes/linux/scan.axle"));
        let ports = no_ports();

        assert_eq!(
            module_file(&base, &ports).expect("no error"),
            None,
            "an undeclared `linux/` must not be reachable as a port directory"
        );
        let _ = fs::remove_dir_all(&root);
    }
}
