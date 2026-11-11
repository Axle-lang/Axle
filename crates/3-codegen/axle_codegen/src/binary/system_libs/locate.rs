//! Which source serves the system libraries of one Windows link.
//!
//! Three sources, asked in this order:
//!
//! 1. the sysroot `AXLE_SYSROOT` names — an explicit choice, so an incomplete
//!    one is refused instead of skipped: an override that silently falls
//!    through to another install overrides nothing;
//! 2. the sysroot Axle manages for the user, when it is complete;
//! 3. the linker's own search (`%LIB%`, then the Visual Studio install LLD
//!    detects), for which nothing is added to the line.
//!
//! A sysroot's directories go on the line as `/LIBPATH:`, which LLD searches
//! before its own, so a machine holding both a sysroot and Visual Studio links
//! against the sysroot, every time.

use std::env;
use std::path::PathBuf;

use crate::error::CodegenError;
use crate::target::TargetSpec;

use super::required::system_libs_missing_in;
use super::sysroot::Sysroot;

/// Names a sysroot directory to link Windows images against.
pub const ENV_AXLE_SYSROOT: &str = "AXLE_SYSROOT";

/// Where a Windows user's per-user data lives.
const ENV_LOCAL_APP_DATA: &str = "LOCALAPPDATA";
/// The home directory, on every other host.
const ENV_HOME: &str = "HOME";
/// The managed sysroot, under the per-user data directory on Windows.
const MANAGED_UNDER_APP_DATA: [&str; 3] = ["Axle", "toolchains", "windows-msvc"];
/// The managed sysroot, under the home directory elsewhere.
const MANAGED_UNDER_HOME: [&str; 3] = [".axle", "toolchains", "windows-msvc"];

/// What stands for the managed sysroot's path on a host that has no place for
/// one.
const NO_MANAGED_SYSROOT: &str = "no per-user directory on this host";

/// The host paths the search reads, taken once so a test can state them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HostPaths {
    /// What `AXLE_SYSROOT` names, when set.
    pub sysroot_override: Option<PathBuf>,
    /// Where Axle keeps the sysroot it manages, when the host has a place for
    /// one.
    pub managed_sysroot: Option<PathBuf>,
}

impl HostPaths {
    /// The paths of the running process.
    pub fn from_environment() -> Self {
        Self {
            sysroot_override: env::var_os(ENV_AXLE_SYSROOT)
                .filter(|value| !value.is_empty())
                .map(PathBuf::from),
            managed_sysroot: managed_sysroot_dir(),
        }
    }
}

/// The directory of the managed sysroot on this host.
fn managed_sysroot_dir() -> Option<PathBuf> {
    let (base, segments) = match env::var_os(ENV_LOCAL_APP_DATA) {
        Some(app_data) => (app_data, MANAGED_UNDER_APP_DATA),
        None => (env::var_os(ENV_HOME)?, MANAGED_UNDER_HOME),
    };
    let mut dir = PathBuf::from(base);
    dir.extend(segments);
    Some(dir)
}

/// Which source serves a link.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SystemLibSource {
    /// The sysroot `AXLE_SYSROOT` names.
    Override,
    /// The sysroot Axle manages.
    Managed,
    /// The linker's own search: `%LIB%`, then a detected Visual Studio.
    Linker,
}

/// The system libraries of one link: their source and the directories it adds
/// to the line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemLibs {
    /// Which of the three sources serves the link.
    pub source: SystemLibSource,
    /// The directories the source adds to the line; empty when the linker
    /// searches by itself.
    pub dirs: Vec<PathBuf>,
}

impl SystemLibs {
    /// The source that serves a link for `target` on a host with `host`'s
    /// paths. A target that is not Windows links none of them.
    pub fn locate(target: &TargetSpec, host: &HostPaths) -> Result<Self, CodegenError> {
        if !target.is_windows() {
            return Ok(Self::left_to_the_linker());
        }
        if let Some(root) = &host.sysroot_override {
            let sysroot = Sysroot::at(root, target.arch);
            return match sysroot.is_complete() {
                true => Ok(Self::from_sysroot(SystemLibSource::Override, &sysroot)),
                false => Err(incomplete_override(&sysroot)),
            };
        }
        let managed = host
            .managed_sysroot
            .as_ref()
            .map(|root| Sysroot::at(root, target.arch))
            .filter(Sysroot::is_complete);
        Ok(match managed {
            Some(sysroot) => Self::from_sysroot(SystemLibSource::Managed, &sysroot),
            None => Self::left_to_the_linker(),
        })
    }

    /// The refusal for a link LLD's `report` says failed for want of a system
    /// library, or `None` when the link failed for another reason.
    pub(crate) fn missing_toolchain(&self, report: &str, host: &HostPaths) -> Option<CodegenError> {
        let missing = system_libs_missing_in(report);
        if missing.is_empty() {
            return None;
        }
        Some(CodegenError::SystemLibsNotFound {
            missing: missing.join(", "),
            searched: self.searched(host),
        })
    }

    /// Where this link looked, in the reader's words.
    fn searched(&self, host: &HostPaths) -> String {
        let dirs = self
            .dirs
            .iter()
            .map(|dir| dir.display().to_string())
            .collect::<Vec<_>>()
            .join(", ");
        match self.source {
            SystemLibSource::Override => format!("{ENV_AXLE_SYSROOT} ({dirs})"),
            SystemLibSource::Managed => format!("the Axle sysroot ({dirs})"),
            SystemLibSource::Linker => {
                let managed = host
                    .managed_sysroot
                    .as_ref()
                    .map(|root| root.display().to_string())
                    .unwrap_or_else(|| NO_MANAGED_SYSROOT.to_string());
                format!(
                    "%LIB%, an installed Visual Studio, and the Axle sysroot ({managed}, absent or incomplete)"
                )
            }
        }
    }

    fn from_sysroot(source: SystemLibSource, sysroot: &Sysroot) -> Self {
        Self {
            source,
            dirs: sysroot.lib_dirs(),
        }
    }

    fn left_to_the_linker() -> Self {
        Self {
            source: SystemLibSource::Linker,
            dirs: Vec::new(),
        }
    }
}

impl TargetSpec {
    /// Refuse an `AXLE_SYSROOT` that cannot serve the link before any LLVM
    /// work, as [`Self::verify_runtime_libs_available`] does for the archives.
    pub(crate) fn verify_system_libs_located(&self) -> Result<(), CodegenError> {
        SystemLibs::locate(self, &HostPaths::from_environment()).map(|_| ())
    }
}

/// The refusal for an `AXLE_SYSROOT` that does not hold the set.
fn incomplete_override(sysroot: &Sysroot) -> CodegenError {
    CodegenError::SystemLibsNotFound {
        missing: sysroot.missing().join(", "),
        searched: format!("{ENV_AXLE_SYSROOT} = {}", sysroot.root().display()),
    }
}

#[cfg(test)]
mod tests {
    use axle_common::target::{Arch, Platform};

    use super::super::sysroot::tests::{fill, scratch_root};
    use super::*;

    fn windows() -> TargetSpec {
        TargetSpec::new(Platform::Windows, Arch::X86_64)
    }

    fn filled(tag: &str, left_out: &[&str]) -> PathBuf {
        let root = scratch_root(tag);
        fill(&Sysroot::at(&root, Arch::X86_64), left_out);
        root
    }

    #[test]
    fn test_locate_complete_override_serves_the_link() {
        let host = HostPaths {
            sysroot_override: Some(filled("override_ok", &[])),
            managed_sysroot: None,
        };

        let libs = SystemLibs::locate(&windows(), &host).expect("a complete sysroot is accepted");

        assert_eq!(libs.source, SystemLibSource::Override);
        assert_eq!(libs.dirs.len(), 3);
    }

    /// An explicit choice that cannot serve is refused, with the missing
    /// library and the variable named — never skipped in favour of a managed
    /// sysroot that happens to be complete.
    #[test]
    fn test_locate_incomplete_override_is_refused_not_skipped() {
        let host = HostPaths {
            sysroot_override: Some(filled("override_partial", &["msvcrt.lib"])),
            managed_sysroot: Some(filled("managed_behind_override", &[])),
        };

        let refusal = SystemLibs::locate(&windows(), &host).expect_err("the override is partial");

        let text = refusal.to_string();
        assert!(text.contains("msvcrt.lib"), "{text}");
        assert!(text.contains(ENV_AXLE_SYSROOT), "{text}");
    }

    #[test]
    fn test_locate_complete_managed_sysroot_serves_the_link() {
        let host = HostPaths {
            sysroot_override: None,
            managed_sysroot: Some(filled("managed_ok", &[])),
        };

        let libs = SystemLibs::locate(&windows(), &host).expect("a managed sysroot is accepted");

        assert_eq!(libs.source, SystemLibSource::Managed);
    }

    /// A managed sysroot is Axle's own guess, so a partial one steps aside and
    /// the linker's search — a Visual Studio install — gets its chance.
    #[test]
    fn test_locate_partial_managed_sysroot_leaves_the_search_to_the_linker() {
        let host = HostPaths {
            sysroot_override: None,
            managed_sysroot: Some(filled("managed_partial", &["kernel32.lib"])),
        };

        let libs = SystemLibs::locate(&windows(), &host).expect("nothing to refuse");

        assert_eq!(libs.source, SystemLibSource::Linker);
        assert!(libs.dirs.is_empty());
    }

    /// A link that died on a system library is reported as a missing
    /// toolchain, naming the library and every place searched.
    #[test]
    fn test_missing_toolchain_names_the_library_and_where_it_looked() {
        let host = HostPaths {
            sysroot_override: None,
            managed_sysroot: Some(scratch_root("never_installed")),
        };
        let libs = SystemLibs::locate(&windows(), &host).expect("nothing to refuse");
        let report = "lld-link: error: could not open 'kernel32.lib': no such file or directory";

        let text = libs
            .missing_toolchain(report, &host)
            .expect("a system library is missing")
            .to_string();

        assert!(text.contains("kernel32.lib"), "{text}");
        assert!(text.contains("never_installed"), "{text}");
        assert!(text.contains("axle toolchain status"), "{text}");
    }

    /// The twin: an ordinary link failure keeps LLD's own report.
    #[test]
    fn test_missing_toolchain_leaves_other_link_failures_alone() {
        let host = HostPaths::default();
        let libs = SystemLibs::locate(&windows(), &host).expect("nothing to refuse");

        assert!(libs
            .missing_toolchain("lld-link: error: undefined symbol: frobnicate", &host)
            .is_none());
    }

    #[test]
    fn test_locate_for_a_target_that_is_not_windows_adds_nothing() {
        let host = HostPaths {
            sysroot_override: Some(filled("ignored_off_windows", &["ucrt.lib"])),
            managed_sysroot: None,
        };
        let linux = TargetSpec::new(Platform::Linux, Arch::X86_64);

        let libs = SystemLibs::locate(&linux, &host).expect("no Windows library is linked");

        assert_eq!(libs.source, SystemLibSource::Linker);
    }
}
