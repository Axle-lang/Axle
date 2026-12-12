//! `axle toolchain install` — put a sysroot where every later link finds it.
//!
//! The compiler does no network, so the download is another binary's:
//! `axle-toolchain`, shipped beside this one. This module runs it into a
//! directory **next to** the managed sysroot, asks the compiler's own list
//! whether what arrived is complete, and only then swaps it into place. An
//! interrupted download therefore never replaces a sysroot that worked, and a
//! partial one is never mistaken for the real thing.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::{env, fs};

use colored::*;

use axle_common::target::{Arch, Target};

use axle_link::system_libs::{HostPaths, Sysroot};

/// The downloader's file name, without the platform's executable suffix.
const DOWNLOADER_STEM: &str = "axle-toolchain";
/// What is appended to the managed sysroot's name while it is being fetched.
const INCOMING_SUFFIX: &str = ".incoming";
/// What the working sysroot is renamed to while its replacement is moved in,
/// so a failed move can put it back.
const PREVIOUS_SUFFIX: &str = ".previous";

/// Fetch a sysroot for `target` and install it as the managed one.
pub(super) fn install(
    target: &Target,
    host: &HostPaths,
    accept_license: bool,
) -> Result<(), String> {
    if !target.is_windows() {
        return Err(format!(
            "{} links through the system's own libraries: there is nothing to install",
            target.triple()
        ));
    }
    let managed = host
        .managed_sysroot
        .as_ref()
        .ok_or("this host has no per-user directory for a sysroot")?;
    let downloader = downloader_beside_this_binary()?;
    let incoming = incoming_dir(managed);
    clear(&incoming)?;

    run_downloader(&downloader, &incoming, target.arch, accept_license)?;

    let missing = Sysroot::at(&incoming, target.arch).missing();
    if !missing.is_empty() {
        return Err(format!(
            "the download finished without {}: it is left in {} and not installed",
            missing.join(", "),
            incoming.display()
        ));
    }
    swap_into_place(&incoming, managed)?;
    println!(
        "{} {}",
        "Installed".green().bold(),
        managed.display().to_string().bold()
    );
    println!("Run `axle toolchain status` to link a program against it.");
    Ok(())
}

/// The directory a fetch lands in before it is trusted: a sibling of the
/// managed sysroot, so the final rename stays on one volume.
fn incoming_dir(managed: &Path) -> PathBuf {
    sibling_with_suffix(managed, INCOMING_SUFFIX)
}

/// `managed`'s name with `suffix` appended, in the same directory.
fn sibling_with_suffix(managed: &Path, suffix: &str) -> PathBuf {
    let mut name = managed.file_name().unwrap_or_default().to_os_string();
    name.push(suffix);
    managed.with_file_name(name)
}

/// The downloader, looked for where an installer puts it: beside this binary.
fn downloader_beside_this_binary() -> Result<PathBuf, String> {
    let this = env::current_exe().map_err(|e| format!("cannot locate this binary: {e}"))?;
    let name = format!("{DOWNLOADER_STEM}{}", env::consts::EXE_SUFFIX);
    let beside = this.with_file_name(&name);
    match beside.is_file() {
        true => Ok(beside),
        false => Err(format!(
            "{name} was not found beside {}: it ships with Axle and does the download",
            this.display()
        )),
    }
}

fn run_downloader(
    downloader: &Path,
    output: &Path,
    arch: Arch,
    accept_license: bool,
) -> Result<(), String> {
    let mut command = Command::new(downloader);
    command
        .arg("install")
        .arg("--output")
        .arg(output)
        .arg("--arch")
        .arg(arch_name(arch));
    if accept_license {
        command.arg("--accept-license");
    }
    // The terminal is inherited: the licence question and the progress bars
    // are the downloader's to show.
    let status = command
        .status()
        .map_err(|e| format!("cannot run {}: {e}", downloader.display()))?;
    match status.success() {
        true => Ok(()),
        // The downloader has already said why.
        false => Err("the download did not complete; nothing was installed".to_string()),
    }
}

/// The architecture as the downloader spells it.
fn arch_name(arch: Arch) -> &'static str {
    match arch {
        Arch::X86_64 => "x86_64",
        Arch::Aarch64 => "aarch64",
    }
}

/// Replace `managed` by `incoming`, which is known complete.
///
/// The working sysroot is renamed aside first and removed only once the new
/// one is in place: a rename that fails (another volume, a file held open on
/// Windows) puts it back, so an install never leaves the machine with none.
fn swap_into_place(incoming: &Path, managed: &Path) -> Result<(), String> {
    let previous = sibling_with_suffix(managed, PREVIOUS_SUFFIX);
    clear(&previous)?;
    let had_working_sysroot = managed.exists();
    if had_working_sysroot {
        fs::rename(managed, &previous).map_err(|e| {
            format!(
                "cannot set aside {} for {}: {e}",
                managed.display(),
                incoming.display()
            )
        })?;
    }
    match fs::rename(incoming, managed) {
        Ok(()) => {
            if let Err(e) = clear(&previous) {
                eprintln!("warning: {e}");
            }
            Ok(())
        }
        Err(e) => {
            if had_working_sysroot {
                // Best effort: the original error is the one worth reporting.
                let _ = fs::rename(&previous, managed);
            }
            Err(format!(
                "cannot move {} to {}: {e}",
                incoming.display(),
                managed.display()
            ))
        }
    }
}

/// Remove `dir` and what it holds; a directory that is not there is already
/// clear.
fn clear(dir: &Path) -> Result<(), String> {
    if !dir.exists() {
        return Ok(());
    }
    fs::remove_dir_all(dir).map_err(|e| format!("cannot remove {}: {e}", dir.display()))
}

#[cfg(test)]
mod tests {
    use std::process;

    use axle_common::target::Platform;

    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        let dir = env::temp_dir().join(format!("axle_install_{tag}_{}", process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn test_incoming_dir_is_a_sibling_of_the_managed_sysroot() {
        let managed = Path::new("/data/Axle/toolchains/windows-msvc");

        let incoming = incoming_dir(managed);

        assert_eq!(incoming.parent(), managed.parent());
        assert_eq!(
            incoming.file_name().and_then(|name| name.to_str()),
            Some("windows-msvc.incoming")
        );
    }

    /// A fetch that arrived replaces whatever was installed before, whole.
    #[test]
    fn test_swap_into_place_replaces_the_previous_sysroot() {
        let root = scratch("swap");
        let managed = root.join("windows-msvc");
        let incoming = incoming_dir(&managed);
        fs::create_dir_all(managed.join("old")).expect("scratch");
        fs::create_dir_all(incoming.join("new")).expect("scratch");

        swap_into_place(&incoming, &managed).expect("the swap succeeds");

        assert!(managed.join("new").is_dir());
        assert!(!managed.join("old").exists());
        assert!(!incoming.exists());
    }

    /// A move that fails must leave the sysroot that worked where it was.
    #[test]
    fn test_swap_into_place_keeps_the_previous_sysroot_when_the_move_fails() {
        let root = scratch("swap_fails");
        let managed = root.join("windows-msvc");
        let incoming = incoming_dir(&managed);
        fs::create_dir_all(managed.join("old")).expect("scratch");

        let refusal = swap_into_place(&incoming, &managed).expect_err("nothing to move in");

        assert!(refusal.contains("cannot move"), "{refusal}");
        assert!(managed.join("old").is_dir(), "the working sysroot survived");
    }

    #[test]
    fn test_clear_of_a_directory_that_is_not_there_succeeds() {
        assert!(clear(&scratch("never_made")).is_ok());
    }

    #[test]
    fn test_install_for_a_target_that_is_not_windows_is_refused() {
        let linux = Target {
            os: Platform::Linux,
            arch: Arch::X86_64,
        };

        let refusal = install(&linux, &HostPaths::default(), false).expect_err("nothing to fetch");

        assert!(refusal.contains("nothing to install"), "{refusal}");
    }
}
