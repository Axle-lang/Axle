//! A directory holding the Windows system libraries without Visual Studio.
//!
//! The layout is the one `xwin splat` writes, so a tree produced by that tool
//! is a sysroot as it stands:
//!
//! ```text
//! <root>/crt/lib/<arch>/        msvcrt.lib, vcruntime.lib, …
//! <root>/sdk/lib/um/<arch>/     kernel32.lib, ws2_32.lib, …
//! <root>/sdk/lib/ucrt/<arch>/   ucrt.lib
//! ```
//!
//! A sysroot serves a link only as a **set**: a tree missing one library must
//! not answer for the nine it has and let the tenth come from another install,
//! because two C runtimes of different versions on one line is the failure a
//! set rule exists to prevent.

use std::path::{Path, PathBuf};

use axle_common::target::Arch;

use super::required::WINDOWS_SYSTEM_LIBS;

/// The MSVC runtime libraries, under the root.
const CRT_LIB_DIR: [&str; 2] = ["crt", "lib"];
/// The Windows API import libraries, under the root.
const SDK_UM_LIB_DIR: [&str; 3] = ["sdk", "lib", "um"];
/// The universal C runtime, under the root.
const SDK_UCRT_LIB_DIR: [&str; 3] = ["sdk", "lib", "ucrt"];

/// A sysroot for one architecture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sysroot {
    root: PathBuf,
    arch: Arch,
}

impl Sysroot {
    /// The sysroot rooted at `root`, read for `arch`.
    pub fn at(root: impl Into<PathBuf>, arch: Arch) -> Self {
        Self {
            root: root.into(),
            arch,
        }
    }

    /// The directory this sysroot is rooted at.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The three directories the linker searches, runtime first.
    pub fn lib_dirs(&self) -> Vec<PathBuf> {
        [&CRT_LIB_DIR[..], &SDK_UM_LIB_DIR[..], &SDK_UCRT_LIB_DIR[..]]
            .into_iter()
            .map(|segments| self.arch_dir_under(segments))
            .collect()
    }

    /// The system libraries none of the three directories holds.
    pub fn missing(&self) -> Vec<&'static str> {
        let dirs = self.lib_dirs();
        WINDOWS_SYSTEM_LIBS
            .iter()
            .map(|lib| lib.file)
            .filter(|file| !dirs.iter().any(|dir| dir.join(file).is_file()))
            .collect()
    }

    /// `true` when every system library is present.
    pub fn is_complete(&self) -> bool {
        self.missing().is_empty()
    }

    fn arch_dir_under(&self, segments: &[&str]) -> PathBuf {
        let mut dir = self.root.clone();
        dir.extend(segments);
        dir.push(arch_dir_name(self.arch));
        dir
    }
}

/// The directory name a sysroot files an architecture under.
fn arch_dir_name(arch: Arch) -> &'static str {
    match arch {
        Arch::X86_64 => "x86_64",
        Arch::Aarch64 => "aarch64",
    }
}

#[cfg(test)]
pub(super) mod tests {
    use std::{env, fs, process};

    use super::*;

    /// A fresh directory for one test, named after it.
    pub(in crate::binary::system_libs) fn scratch_root(tag: &str) -> PathBuf {
        let root = env::temp_dir().join(format!("axle_sysroot_{tag}_{}", process::id()));
        let _ = fs::remove_dir_all(&root);
        root
    }

    /// Write every system library except `left_out` into `sysroot`.
    pub(in crate::binary::system_libs) fn fill(sysroot: &Sysroot, left_out: &[&str]) {
        let dirs = sysroot.lib_dirs();
        for dir in &dirs {
            fs::create_dir_all(dir).expect("a scratch directory can be created");
        }
        let kept = WINDOWS_SYSTEM_LIBS
            .iter()
            .map(|lib| lib.file)
            .filter(|file| !left_out.contains(file));
        // Spread over the three directories, as a real tree is.
        for (index, file) in kept.enumerate() {
            let dir = &dirs[index % dirs.len()];
            fs::write(dir.join(file), b"").expect("a scratch file can be written");
        }
    }

    #[test]
    fn test_sysroot_holding_every_library_is_complete() {
        let sysroot = Sysroot::at(scratch_root("complete"), Arch::X86_64);
        fill(&sysroot, &[]);

        assert!(sysroot.is_complete(), "missing: {:?}", sysroot.missing());
    }

    #[test]
    fn test_sysroot_missing_one_library_names_it() {
        let sysroot = Sysroot::at(scratch_root("partial"), Arch::X86_64);
        fill(&sysroot, &["ucrt.lib"]);

        assert_eq!(sysroot.missing(), vec!["ucrt.lib"]);
        assert!(!sysroot.is_complete());
    }

    /// A tree filled for one architecture does not answer for another.
    #[test]
    fn test_sysroot_is_read_per_architecture() {
        let root = scratch_root("per_arch");
        fill(&Sysroot::at(&root, Arch::X86_64), &[]);

        assert!(!Sysroot::at(&root, Arch::Aarch64).is_complete());
    }

    #[test]
    fn test_sysroot_that_does_not_exist_misses_everything() {
        let sysroot = Sysroot::at(scratch_root("absent"), Arch::X86_64);

        assert_eq!(sysroot.missing().len(), WINDOWS_SYSTEM_LIBS.len());
    }
}
