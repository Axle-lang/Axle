//! The output path of a build, made ready before anything is compiled.
//!
//! A build spends seconds in analysis and code generation before it writes a
//! byte, so an output that cannot be written is worth learning about first. The
//! case that matters is a previous build's executable still running: the
//! operating system refuses to replace it, and the linker's refusal does not
//! reach the user as a message. Asking up front turns that into a sentence that
//! names the file and the likely cause.
//!
//! Entry: the path the artefact will be written to. Exit: its parent directory
//! exists, and a file already there can be opened for writing.

use std::fs::{self, OpenOptions};
use std::path::Path;

/// Make `out` ready to be written: create its parent directory (`-o dir/x` with
/// no `dir/`), then refuse an existing file nothing can write to.
///
/// # Errors
/// The sentence to print, when the directory cannot be created or the existing
/// artefact cannot be opened for writing.
pub(super) fn prepare(out: &str) -> Result<(), String> {
    create_parent(Path::new(out))?;
    refuse_unwritable(Path::new(out))
}

/// A bare filename has an empty parent and is a no-op.
fn create_parent(out: &Path) -> Result<(), String> {
    match out.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => fs::create_dir_all(parent)
            .map_err(|e| format!("cannot create output directory {}: {}", parent.display(), e)),
        _ => Ok(()),
    }
}

/// An artefact left by an earlier build is opened for writing, without
/// truncating it, and closed again: the same refusal the linker would meet, one
/// compile earlier. Nothing is asked of a path that does not exist yet.
fn refuse_unwritable(out: &Path) -> Result<(), String> {
    if !out.is_file() {
        return Ok(());
    }
    OpenOptions::new()
        .write(true)
        .open(out)
        .map(drop)
        .map_err(|e| {
            format!(
                "cannot write {}: {} (is the previous build still running?)",
                out.display(),
                e
            )
        })
}

#[cfg(test)]
mod tests {
    use std::env;
    use std::process;

    use super::*;

    /// A scratch directory named for this process, so parallel test runs of the
    /// workspace never share one.
    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = env::temp_dir().join(format!("axle_output_path_{}_{}", process::id(), name));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("the scratch directory is creatable");
        dir
    }

    /// Undo the read-only mark a test set, so the scratch directory can be removed.
    ///
    /// `set_readonly(false)` is flagged for making a file world-writable on Unix;
    /// the file here was created by the test a moment earlier, inside a scratch
    /// directory named for this process, so that cannot matter.
    #[allow(clippy::permissions_set_readonly_false)]
    fn restore_writable(path: &Path) {
        if let Ok(metadata) = fs::metadata(path) {
            let mut permissions = metadata.permissions();
            permissions.set_readonly(false);
            let _ = fs::set_permissions(path, permissions);
        }
    }

    /// Whether this process can still write a file marked read-only.
    ///
    /// A privileged user (`root` in a build container) is not bound by the
    /// permission bits, so the mark denies nothing and there is no refusal for
    /// `prepare` to make: the premise of the read-only test does not hold.
    fn writable_despite_its_mark(path: &Path) -> bool {
        OpenOptions::new().write(true).open(path).is_ok()
    }

    #[test]
    fn test_prepare_creates_the_missing_parent_directory() {
        let dir = scratch("parent");
        let out = dir.join("nested").join("app");
        prepare(out.to_str().expect("a UTF-8 temp path")).expect("a new output is ready");
        assert!(dir.join("nested").is_dir());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_prepare_accepts_an_existing_writable_artefact() {
        let dir = scratch("writable");
        let out = dir.join("app");
        fs::write(&out, b"previous build").expect("the artefact is writable");
        prepare(out.to_str().expect("a UTF-8 temp path")).expect("a writable artefact is ready");
        assert_eq!(
            fs::read(&out).expect("the artefact is readable"),
            b"previous build",
            "the check must not truncate what it asks about"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_prepare_refuses_a_read_only_artefact_and_names_it() {
        let dir = scratch("read_only");
        let out = dir.join("app");
        fs::write(&out, b"previous build").expect("the artefact is writable");
        let mut permissions = fs::metadata(&out)
            .expect("the artefact has metadata")
            .permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&out, permissions).expect("the artefact can be made read-only");
        if writable_despite_its_mark(&out) {
            restore_writable(&out);
            let _ = fs::remove_dir_all(&dir);
            return;
        }

        let refusal = prepare(out.to_str().expect("a UTF-8 temp path"))
            .expect_err("a file nothing can write to must be refused");
        assert!(refusal.contains("cannot write"), "got: {refusal}");
        assert!(refusal.contains("app"), "the file must be named: {refusal}");

        restore_writable(&out);
        let _ = fs::remove_dir_all(&dir);
    }

    /// The case this module exists for: the previous build's executable is held
    /// open by a running process, which Windows refuses to overwrite.
    #[cfg(windows)]
    #[test]
    fn test_prepare_refuses_an_artefact_a_process_holds_open() {
        use std::os::windows::fs::OpenOptionsExt;

        let dir = scratch("held");
        let out = dir.join("app.exe");
        fs::write(&out, b"previous build").expect("the artefact is writable");
        // Share mode zero: no other handle may be opened while this one lives,
        // which is what a running image looks like to a writer.
        let _held = OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&out)
            .expect("the artefact can be held open");

        let refusal = prepare(out.to_str().expect("a UTF-8 temp path"))
            .expect_err("a held artefact must be refused");
        assert!(refusal.contains("still running"), "got: {refusal}");
        drop(_held);
        let _ = fs::remove_dir_all(&dir);
    }
}
