// Every entry point below takes a raw pointer because the C ABI it
// implements does; the dereference is confined to `CPath::from_c`, whose
// `# Safety` section states the precondition the ABI places on a caller.
#![allow(clippy::not_unsafe_ptr_arg_deref)]
//! The `extern "C"` entry points `std/io/path` and `std/sys/process` bind
//! through
//! `@link(symbol = …)` in `axle_stdlib/axle/ffi/runtime.axle`, in two wire shapes:
//!
//! * **a path in, a code out** — `0` is success for the mutating calls,
//!   `0 / 1 / 2` is nothing / file / directory for the query.
//! * **a path out** — the caller owns the buffer and states its capacity; the
//!   return is the byte length written, or `-1`, and **no NUL is appended**.
//!   A path that does not fit is `-1`, not a short write.
//! * **a path in, a stream out** — `axle_rt_file_open` answers the `FILE*`
//!   the C library's own `fread` / `fwrite` / `fclose` take, or null.

use std::os::raw::{c_char, c_void};
use std::ptr::{self, copy_nonoverlapping};

use super::path::CPath;
use super::sys::{self, is_separator};
use super::{Kind, OpenMode, PathRefusal, MAX_REMOVE_DEPTH};

/// What exists at `path`: 0 = nothing (or query failure), 1 = regular file,
/// 2 = directory. Symlinks are **followed**, so a link to a file answers 1;
/// entries that are neither file nor directory (sockets, devices) answer 0.
#[no_mangle]
pub extern "C" fn axle_rt_path_kind(path: *const c_char) -> i32 {
    // SAFETY: the `axle_rt_*` ABI requires a NUL-terminated buffer — a C
    // string carries no length, so there is nothing here that could check it
    // — and `from_c` handles the null case itself. See `CPath::from_c`.
    let Some(path) = (unsafe { CPath::from_c(path) }) else {
        return Kind::Missing.code();
    };
    sys::kind(&path).code()
}

/// Last-modification time of `path` as milliseconds since the Unix epoch, or
/// -1 when the path cannot be stat-ed. Symlinks are followed.
///
/// A pre-epoch timestamp clamps to `0`: the failure sentinel is negative, so
/// a negative mtime would be read as a missing file.
#[no_mangle]
pub extern "C" fn axle_rt_path_mtime_ms(path: *const c_char) -> i64 {
    // SAFETY: as in `axle_rt_path_kind`.
    let Some(path) = (unsafe { CPath::from_c(path) }) else {
        return -1;
    };
    sys::mtime_millis(&path).map_or(-1, |ms| ms.max(0))
}

/// Move this process's working directory to `path`. Returns 0 on success,
/// non-zero when the platform refused — the path does not exist, is not a
/// directory, or is not reachable by this process.
///
/// A seam rather than a libc binding, for the reason the environment has one:
/// the narrow `_chdir` renders its argument through the process ANSI code
/// page, so a directory whose name holds anything outside it addresses the
/// wrong path or none at all. The wide entry point is the only one that
/// carries the name the user typed.
#[no_mangle]
pub extern "C" fn axle_rt_chdir(path: *const c_char) -> i32 {
    // SAFETY: as in `axle_rt_path_kind`.
    let Some(path) = (unsafe { CPath::from_c(path) }) else {
        return 1;
    };
    i32::from(!sys::set_current_dir(&path))
}

/// Create the directory at `path`; the parent must already exist. Returns 0
/// on success, non-zero on failure — **including when the directory is
/// already there**, which the Axle side's `Path::mkdir` turns into an
/// `IOException`. `mkdirs` is the call that tolerates one.
#[no_mangle]
pub extern "C" fn axle_rt_mkdir(path: *const c_char) -> i32 {
    // SAFETY: as in `axle_rt_path_kind`.
    let Some(path) = (unsafe { CPath::from_c(path) }) else {
        return 1;
    };
    i32::from(!sys::create_dir(&path))
}

/// Create the directory at `path` and every missing ancestor. Returns 0 on
/// success, non-zero on failure; a path that is already a directory is a
/// success, since there is nothing left to create.
#[no_mangle]
pub extern "C" fn axle_rt_mkdirs(path: *const c_char) -> i32 {
    // SAFETY: as in `axle_rt_path_kind`.
    let Some(path) = (unsafe { CPath::from_c(path) }) else {
        return 1;
    };
    i32::from(!create_dir_all(&path))
}

/// Remove `path`: a directory is emptied and removed recursively, anything
/// else — a file, a socket, a symlink of either kind — as a single entry.
/// Returns 0 on success, non-zero on failure; a missing path **is** a
/// failure.
///
/// Two bounds, both refusals:
///
/// * **A symlink is removed, never followed, and that holds against a tree
///   changing under the walk.** The descent is addressed by *descriptor*: a
///   directory is opened `O_DIRECTORY | O_NOFOLLOW`, which refuses a link and
///   a non-directory in the same call that opens it, and every question about
///   a child — what it is, and its removal — is asked of that descriptor with
///   `fstatat` / `unlinkat`. The kernel resolves the name once, relative to a
///   directory this process already holds, so there is no window between
///   classifying an entry and acting on it for a writer to put a link into.
/// * **The descent stops at [`MAX_REMOVE_DEPTH`]**, reporting failure. What
///   was already removed stays removed: the failure means "this tree is not
///   gone", not "nothing happened". The bound is on nesting alone — a
///   descriptor descent builds no concatenated path, so the depth reachable
///   is not also bounded by `MAX_PATH_BYTES`.
#[no_mangle]
pub extern "C" fn axle_rt_remove_recursive(path: *const c_char) -> i32 {
    // SAFETY: as in `axle_rt_path_kind`.
    let Some(path) = (unsafe { CPath::from_c(path) }) else {
        return 1;
    };
    // Nothing at the top-level path is a failure here: the caller named
    // something to remove and it was never there. Inside the walk the same
    // verdict is success — see [`Removed`].
    i32::from(remove_named_path(&path) != Removed::Yes)
}

/// Write the current working directory into `buf` (capacity `cap` bytes, no
/// NUL). Returns the byte length, or -1 when the query fails or the path does
/// not fit.
#[no_mangle]
pub extern "C" fn axle_rt_getcwd(buf: *mut c_char, cap: i64) -> i64 {
    let mut path = CPath::empty();
    if let Err(why) = sys::current_dir(&mut path) {
        return why.code();
    }
    path_into_buffer(buf, cap, &path)
}

/// Write the running executable's path into `buf` (capacity `cap` bytes, no
/// NUL). Returns the byte length, or -1 when the OS refuses to disclose it or
/// the path does not fit.
#[no_mangle]
pub extern "C" fn axle_rt_exe_path(buf: *mut c_char, cap: i64) -> i64 {
    let mut path = CPath::empty();
    if let Err(why) = sys::current_exe(&mut path) {
        return why.code();
    }
    path_into_buffer(buf, cap, &path)
}

/// Open `path` for reading or writing and answer its `FILE*`, or null when
/// the platform refused — the failure report `fopen` makes, which is what the
/// standard library's stream classes already read. A **directory** is refused
/// in the read mode as well, and the refusal is the seam's own rather than an
/// answer inherited from the C library: a `fopen` that succeeds on one leaves
/// the `EISDIR` for the first `read`, so a caller reading a non-null stream as
/// "a file is there and can be read" is answered wrongly by a path that names
/// no file.
///
/// `mode` is an [`OpenMode`] code, each opened in **binary** form; a code
/// naming no mode refuses the open rather than picking one.
///
/// A seam rather than libc's `fopen`, for the reason [`axle_rt_chdir`] has
/// one: the narrow entry point renders its argument through the process ANSI
/// code page on Windows, so a file whose name carries anything outside it
/// cannot be opened — while `Path::exists` on that same name answered `true`,
/// having already come through here.
#[no_mangle]
pub extern "C" fn axle_rt_file_open(path: *const c_char, mode: i32) -> *mut c_void {
    // SAFETY: as in `axle_rt_path_kind`.
    let Some(path) = (unsafe { CPath::from_c(path) }) else {
        return ptr::null_mut();
    };
    let Some(mode) = OpenMode::from_code(mode) else {
        return ptr::null_mut();
    };
    sys::open_file(&path, mode)
}

/// Create `path` and every missing ancestor.
///
/// An ancestor's verdict is deliberately unread — one that already exists
/// fails to be created and is nonetheless what was wanted. Only the last
/// verdict counts, and it admits the same tolerance.
fn create_dir_all(path: &CPath) -> bool {
    let bytes = path.as_bytes();
    if bytes.is_empty() {
        // Nothing named is nothing to create — `std::fs::create_dir_all`'s
        // own answer for the empty path, which is what `Path::from("")`
        // reaches here.
        return true;
    }
    // From 1, so a leading separator stays part of the first ancestor.
    for idx in 1..bytes.len() {
        if !bytes.get(idx).copied().is_some_and(is_separator) {
            continue;
        }
        if let Some(ancestor) = path.prefix(idx) {
            let _created = sys::create_dir(&ancestor);
        }
    }
    sys::create_dir(path) || sys::kind(path) == Kind::Directory
}

/// What one entry's removal produced.
///
/// Three states and not a `bool`, because "there was nothing there" is the
/// goal state for a child and a failure for the path the caller named, and one
/// verdict cannot be both. Collapsing them made an entry that vanished
/// concurrently — another process's removal, a self-deleting temporary — fail
/// its parent's walk, which then skipped the parent's own `rmdir` and reported
/// a tree it had successfully emptied as one it could not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Removed {
    /// It is gone, and this call is what removed it.
    Yes,
    /// Nothing was there to remove.
    Nothing,
    /// It is still there.
    No,
}

/// Remove whatever the caller named — the one step that still has to be taken
/// by path, because a descent needs a directory to start from.
///
/// A directory is opened `O_DIRECTORY | O_NOFOLLOW` and emptied through that
/// descriptor; anything else, including a symlink to a directory, is unlinked
/// as the entry it is. The open is what classifies: a path that is a link
/// fails it and falls to the entry arm, which is the reading a separate
/// `lstat` used to give and now cannot disagree with.
fn remove_named_path(path: &CPath) -> Removed {
    if let Some(dir) = sys::open_dir_nofollow(path) {
        // Emptied through the descriptor, then removed by the only name it
        // has. The removal is by path because the root has no parent this
        // walk holds — and it is a `rmdir`, which never follows a link even
        // if one took the name in the meantime.
        if empty_dir(&dir, MAX_REMOVE_DEPTH) && sys::remove_empty_dir(path) {
            return Removed::Yes;
        }
        return Removed::No;
    }
    // Not a directory this process can descend: a file, a socket, a symlink
    // of either kind, or nothing at all.
    match sys::link_kind(path) {
        Kind::Missing => Removed::Nothing,
        // A directory the open refused — a permission, a descriptor limit —
        // is still there, and saying so is what keeps the caller from
        // reading a refusal as a removal.
        Kind::Directory => Removed::No,
        Kind::File | Kind::Other => {
            if sys::remove_entry(path) {
                Removed::Yes
            } else {
                Removed::No
            }
        }
    }
}

/// Empty `dir`, descending at most `depth` more levels. `true` when nothing
/// is left in it.
///
/// Every entry is classified and removed **through `dir`'s descriptor**, so
/// the name a removal acts on is the one the listing produced, resolved
/// against a directory this process is holding open. That is the property the
/// path-addressed walk could not have: there is no second resolution of the
/// same name for a writer to redirect.
fn empty_dir(dir: &sys::DirHandle, depth: u32) -> bool {
    let mut emptied = true;
    let listed = sys::read_dir_in(dir, &mut |name| {
        if !remove_child(dir, name, depth) {
            // Not removable, so this directory will not be either. Listing
            // continues: the rest of the tree still goes and the failure is
            // reported once, at the top.
            emptied = false;
        }
        true
    });
    emptied && listed
}

/// Remove the entry `name` of `dir`. `true` when it is gone — which includes
/// an entry that was already not there, since a child that vanished under the
/// walk is the state this walk wanted.
fn remove_child(dir: &sys::DirHandle, name: &[u8], depth: u32) -> bool {
    match sys::child_link_kind(dir, name) {
        // Concurrently removed, by another process or by a self-deleting
        // temporary. The goal state for a child, and only the path the
        // caller named reports it as a failure.
        Kind::Missing => true,
        Kind::Directory => {
            let Some(deeper) = depth.checked_sub(1) else {
                return false;
            };
            // Opened, not merely classified: if the name is a symlink by the
            // time this runs, `O_NOFOLLOW` refuses it and nothing under the
            // target is touched. The `unlinkat` below then removes the link.
            let Some(child) = sys::open_child_dir_nofollow(dir, name) else {
                return sys::unlink_child(dir, name);
            };
            let emptied = empty_dir(&child, deeper);
            // Closed before the removal: a descriptor does not have to be
            // released for `unlinkat` to work on unix, but holding it past
            // the call keeps a bounded recursion's descriptor count at one
            // per level rather than one per level plus its children.
            drop(child);
            emptied && sys::remove_child_dir(dir, name)
        }
        // A file, a socket, a device — and a symlink of either kind,
        // unlinked as the entry it is.
        Kind::File | Kind::Other => sys::unlink_child(dir, name),
    }
}

/// Copy `path`'s bytes into `buf` (capacity `cap`, no NUL appended). The byte
/// length written, or a [`PathRefusal`] code.
///
/// The buffer being too small is `DoesNotFit` and not `TooLong`, and the
/// difference is whose bound was reached: this one is the caller's, and the
/// caller can pass a bigger one. A null pointer or a negative capacity is not
/// a bound at all — the request was malformed — and reports unavailable.
fn path_into_buffer(buf: *mut c_char, cap: i64, path: &CPath) -> i64 {
    let bytes = path.as_bytes();
    let Ok(len) = i64::try_from(bytes.len()) else {
        return PathRefusal::TooLong.code();
    };
    if buf.is_null() || cap < 0 {
        return PathRefusal::Unavailable.code();
    }
    if len > cap {
        return PathRefusal::DoesNotFit.code();
    }
    // SAFETY: `buf` is non-null with `cap` writable bytes per the caller, the
    // fit check bounds the copy, and `bytes` lives in this frame so the
    // regions cannot overlap.
    unsafe {
        copy_nonoverlapping(bytes.as_ptr(), buf as *mut u8, bytes.len());
    }
    len
}

#[cfg(test)]
mod tests {
    use std::ffi::CString;
    use std::path::{Path, PathBuf};
    use std::{env, fs, ptr};

    use super::*;

    /// A scratch directory unique to one test, removed through the shim
    /// under test so a leftover cannot make a later run pass.
    struct Scratch {
        root: PathBuf,
    }

    impl Scratch {
        fn new(name: &str) -> Scratch {
            let root = env::temp_dir().join(format!("axle_fs_shims_{name}"));
            let scratch = Scratch { root };
            scratch.remove_root();
            fs::create_dir_all(&scratch.root).expect("the scratch root is creatable");
            scratch
        }

        fn c(&self, rel: &str) -> CString {
            let joined = if rel.is_empty() {
                self.root.clone()
            } else {
                self.root.join(rel)
            };
            CString::new(joined.to_string_lossy().as_bytes().to_vec())
                .expect("a temp path carries no NUL")
        }

        fn remove_root(&self) {
            let raw = CString::new(self.root.to_string_lossy().as_bytes().to_vec())
                .expect("a temp path carries no NUL");
            axle_rt_remove_recursive(raw.as_ptr());
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            self.remove_root();
        }
    }

    #[test]
    fn test_path_kind_separates_a_file_from_a_directory() {
        let s = Scratch::new("kind");
        fs::write(s.root.join("f.txt"), b"x").expect("writable scratch");
        fs::create_dir(s.root.join("d")).expect("creatable scratch");
        assert_eq!(axle_rt_path_kind(s.c("f.txt").as_ptr()), 1);
        assert_eq!(axle_rt_path_kind(s.c("d").as_ptr()), 2);
        assert_eq!(axle_rt_path_kind(s.c("absent").as_ptr()), 0);
        assert_eq!(axle_rt_path_kind(ptr::null()), 0);
    }

    #[test]
    fn test_path_mtime_of_a_fresh_file_is_plausible_and_moves_on_a_write() {
        let s = Scratch::new("mtime");
        let file = s.root.join("f.txt");
        fs::write(&file, b"one").expect("writable scratch");
        let first = axle_rt_path_mtime_ms(s.c("f.txt").as_ptr());
        // The first ten-digit epoch second (2001-09-09): a file created by
        // this test cannot predate it, and no sentinel clears it.
        assert!(first > 1_000_000_000_000, "implausible mtime {first}");
        assert_eq!(axle_rt_path_mtime_ms(s.c("absent").as_ptr()), -1);
        assert_eq!(axle_rt_path_mtime_ms(ptr::null()), -1);

        // Filesystem timestamp granularity is coarser than this loop, so the
        // rewrite is retried until the clock moves rather than slept on.
        let mut moved = false;
        for _ in 0..200 {
            fs::write(&file, b"two").expect("writable scratch");
            if axle_rt_path_mtime_ms(s.c("f.txt").as_ptr()) > first {
                moved = true;
                break;
            }
        }
        assert!(moved, "a rewritten file must report a later mtime");
    }

    #[test]
    fn test_mkdir_refuses_a_missing_parent_and_an_existing_directory() {
        let s = Scratch::new("mkdir");
        assert_eq!(axle_rt_mkdir(s.c("child").as_ptr()), 0);
        assert_eq!(axle_rt_path_kind(s.c("child").as_ptr()), 2);
        assert_ne!(
            axle_rt_mkdir(s.c("child").as_ptr()),
            0,
            "creating a directory that is already there is a failure"
        );
        assert_ne!(
            axle_rt_mkdir(s.c("no/such/parent").as_ptr()),
            0,
            "the single-level create does not build ancestors"
        );
    }

    #[test]
    fn test_mkdirs_builds_every_ancestor_and_tolerates_an_existing_tree() {
        let s = Scratch::new("mkdirs");
        assert_eq!(axle_rt_mkdirs(s.c("a/b/c").as_ptr()), 0);
        assert_eq!(axle_rt_path_kind(s.c("a").as_ptr()), 2);
        assert_eq!(axle_rt_path_kind(s.c("a/b").as_ptr()), 2);
        assert_eq!(axle_rt_path_kind(s.c("a/b/c").as_ptr()), 2);
        assert_eq!(
            axle_rt_mkdirs(s.c("a/b/c").as_ptr()),
            0,
            "an existing tree leaves nothing to create"
        );
    }

    #[test]
    fn test_mkdirs_over_a_file_reports_failure() {
        let s = Scratch::new("mkdirs_file");
        fs::write(s.root.join("f"), b"x").expect("writable scratch");
        assert_ne!(
            axle_rt_mkdirs(s.c("f").as_ptr()),
            0,
            "a regular file is not a directory that already exists"
        );
    }

    #[test]
    fn test_remove_recursive_empties_a_nested_tree() {
        let s = Scratch::new("remove");
        fs::create_dir_all(s.root.join("a/b/c")).expect("creatable scratch");
        fs::write(s.root.join("a/f1"), b"x").expect("writable scratch");
        fs::write(s.root.join("a/b/f2"), b"y").expect("writable scratch");
        fs::write(s.root.join("a/b/c/f3"), b"z").expect("writable scratch");
        assert_eq!(axle_rt_remove_recursive(s.c("a").as_ptr()), 0);
        assert_eq!(axle_rt_path_kind(s.c("a").as_ptr()), 0);
    }

    #[test]
    fn test_remove_recursive_of_a_missing_path_reports_failure() {
        let s = Scratch::new("remove_missing");
        assert_ne!(axle_rt_remove_recursive(s.c("absent").as_ptr()), 0);
        assert_ne!(axle_rt_remove_recursive(ptr::null()), 0);
    }

    #[test]
    fn test_remove_recursive_of_a_single_file_removes_it() {
        let s = Scratch::new("remove_file");
        fs::write(s.root.join("f"), b"x").expect("writable scratch");
        assert_eq!(axle_rt_remove_recursive(s.c("f").as_ptr()), 0);
        assert_eq!(axle_rt_path_kind(s.c("f").as_ptr()), 0);
    }

    /// A read-only entry is removed, not refused. Windows lets neither
    /// delete verb unlink one, and the bit is ordinary — an archive extracts
    /// them, a version-control checkout sets them — so a single such file
    /// would otherwise make a whole recursive remove fail. On a unix the
    /// mode bits do not gate `unlink` at all, so this passes there whatever
    /// the shim does; the platform it discriminates is Windows.
    #[test]
    fn test_remove_recursive_removes_a_read_only_file() {
        let s = Scratch::new("remove_readonly");
        let file = s.root.join("locked");
        fs::write(&file, b"x").expect("writable scratch");
        let mut perms = fs::metadata(&file)
            .expect("the file was just written")
            .permissions();
        perms.set_readonly(true);
        fs::set_permissions(&file, perms).expect("the read-only bit is settable");

        assert_eq!(
            axle_rt_remove_recursive(s.c("locked").as_ptr()),
            0,
            "a read-only file is deleted, not reported undeletable"
        );
        assert_eq!(axle_rt_path_kind(s.c("locked").as_ptr()), 0);
    }

    /// A tree deeper than [`MAX_REMOVE_DEPTH`] reports a failure code rather
    /// than overflowing the stack, and the deepest levels survive.
    ///
    /// **Every level is one character**, so the whole tree is shorter than any
    /// path bound a platform imposes and the depth bound is the only thing
    /// left that can refuse it. Named levels (`l0`, `l1`, …) put the tree past
    /// `MAX_PATH` around level 45, and the test then passed on Windows for a
    /// reason it was not written to check: raising `MAX_REMOVE_DEPTH` left it
    /// green.
    #[test]
    fn test_remove_recursive_past_the_depth_bound_refuses() {
        let s = Scratch::new("remove_depth");
        let mut deep = s.root.clone();
        for _ in 0..(MAX_REMOVE_DEPTH + 4) {
            deep = deep.join("d");
        }
        fs::create_dir_all(&deep).expect("creatable scratch");
        assert!(
            deep.as_os_str().len() < 248,
            "the tree must stay inside every path bound, or the refusal \
             this checks is not the one being measured: {}",
            deep.display()
        );
        assert_ne!(
            axle_rt_remove_recursive(s.c("d").as_ptr()),
            0,
            "a tree past the bound is refused, not walked"
        );
        assert!(deep.exists(), "the refusal stops before the deepest level");
    }

    /// A path past the platform's legacy limit is an ordinary path: it is
    /// created, queried and removed through the shims like any other.
    ///
    /// Windows caps the `…W` entry points at `MAX_PATH` unless the path is
    /// handed over in the verbatim form, and the failure that cap produces is
    /// `ERROR_PATH_NOT_FOUND` — reported as [`Kind::Missing`], so a tree the
    /// process cannot address reads as a tree that is not there. The three
    /// verbs are asserted together because each reaches a different family of
    /// entry point: the attribute query, the create, and the directory walk.
    ///
    /// Shallow on purpose — twelve levels against a bound of
    /// [`MAX_REMOVE_DEPTH`] — so the depth bound cannot be what answers.
    #[test]
    fn test_shims_address_a_path_past_the_legacy_limit() {
        let s = Scratch::new("longpath");
        let level = "w".repeat(30);
        let mut rel = String::from("deep");
        for _ in 0..12 {
            rel.push('/');
            rel.push_str(&level);
        }
        let deep = s.c(&rel);
        let joined = deep.to_string_lossy().into_owned();
        assert!(
            joined.len() > 260,
            "the case needs a path past the legacy limit, got {}",
            joined.len()
        );

        assert_eq!(
            axle_rt_mkdirs(deep.as_ptr()),
            0,
            "a long path is created, not refused"
        );
        assert_eq!(
            axle_rt_path_kind(deep.as_ptr()),
            2,
            "a long path answers as the directory it is, not as missing"
        );
        assert!(
            axle_rt_path_mtime_ms(deep.as_ptr()) > 1_000_000_000_000,
            "a long path carries a readable mtime"
        );
        assert_eq!(
            axle_rt_remove_recursive(s.c("deep").as_ptr()),
            0,
            "a long tree is walked and removed"
        );
        assert_eq!(axle_rt_path_kind(s.c("deep").as_ptr()), 0);
    }

    /// Link `link` at `target`, or `false` when the platform will not let
    /// this process create one.
    ///
    /// Windows gates directory *symlinks* behind Developer Mode, so an
    /// unprivileged run falls back to a junction — the same thing to the code
    /// under test, a reparse point carrying the directory attribute. If
    /// neither works the guard reports what it could not test.
    fn link_dir(target: &Path, link: &Path) -> bool {
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(target, link).is_ok()
        }
        #[cfg(windows)]
        {
            if std::os::windows::fs::symlink_dir(target, link).is_ok() {
                return true;
            }
            std::process::Command::new("cmd")
                .args(["/c", "mklink", "/J"])
                .arg(link)
                .arg(target)
                .output()
                .is_ok_and(|out| out.status.success())
        }
    }

    /// The recursive remove unlinks a directory symlink instead of walking
    /// into it — a walk that followed one would delete outside the tree it
    /// was given. The proof is what survives: the target's contents.
    #[test]
    fn test_remove_recursive_unlinks_a_directory_symlink_without_following_it() {
        let s = Scratch::new("remove_symlink");
        let outside = s.root.join("outside");
        fs::create_dir_all(&outside).expect("creatable scratch");
        fs::write(outside.join("keep.txt"), b"x").expect("writable scratch");
        let tree = s.root.join("tree");
        fs::create_dir_all(&tree).expect("creatable scratch");
        if !link_dir(&outside, &tree.join("link")) {
            eprintln!(
                "test_remove_recursive_unlinks_a_directory_symlink_without_following_it: \
                 SKIPPED — this process may not create a directory symlink"
            );
            return;
        }
        assert_eq!(axle_rt_remove_recursive(s.c("tree").as_ptr()), 0);
        assert_eq!(
            axle_rt_path_kind(s.c("tree").as_ptr()),
            0,
            "the tree is gone"
        );
        assert!(
            outside.join("keep.txt").exists(),
            "the link's target must be untouched"
        );
    }

    /// The descent refuses a link at the **open**, which is the property the
    /// path-addressed walk could not have.
    ///
    /// These ask the seam directly rather than through
    /// `axle_rt_remove_recursive`, and that is deliberate: what closes the
    /// substitution race is that classifying and acting are one resolution by
    /// the kernel, and no end-to-end test can observe *that* — it can only
    /// observe the outcome of a race it would have to win. A test that has to
    /// win a sub-microsecond window is a test that passes on broken code most
    /// of the time, which is worse than none. What is checkable is the
    /// mechanism, and it is checked here.
    /// The refusal codes are an ABI, so they are pinned here rather than left
    /// to whatever the enum's order happens to be.
    ///
    /// `std/io/path` reads these numbers, and a program can too: renumbering
    /// them silently would turn "not UTF-8" into "does not fit" at every call
    /// site that had learned to tell them apart. Written out as literals,
    /// deliberately — a test that asked `PathRefusal::NotUtf8.code()` twice
    /// would agree with itself after any renumbering.
    #[test]
    fn test_path_refusal_codes_are_the_abi() {
        assert_eq!(PathRefusal::Unavailable.code(), -1);
        assert_eq!(PathRefusal::NotUtf8.code(), -2);
        assert_eq!(PathRefusal::TooLong.code(), -3);
        assert_eq!(PathRefusal::DoesNotFit.code(), -4);
    }

    /// The open-mode codes are the wire, not an ordering of an enum: the
    /// `.axle` side spells the same three numbers (`std/ffi/runtime`), so a
    /// renumbering here has to break a test rather than a program's reading
    /// of the mode it asked for.
    #[test]
    fn test_open_mode_codes_are_the_abi() {
        assert_eq!(OpenMode::from_code(0), Some(OpenMode::Read));
        assert_eq!(OpenMode::from_code(1), Some(OpenMode::Write));
        assert_eq!(OpenMode::from_code(2), Some(OpenMode::Append));
        assert_eq!(OpenMode::from_code(3), None);
        assert_eq!(OpenMode::from_code(-1), None);
    }

    /// A mode nothing names opens nothing, rather than reading as the first
    /// variant — a stream opened for writing where the caller asked for a
    /// mode that does not exist would truncate the file.
    #[test]
    fn test_file_open_with_an_unknown_mode_refuses() {
        let path = b"whatever\0";
        let opened = axle_rt_file_open(path.as_ptr() as *const c_char, 7);
        assert!(opened.is_null());
    }

    /// A non-ASCII name opens, and the bytes written to it come back — the
    /// narrow entry point could not address this file at all on Windows.
    #[test]
    fn test_file_open_round_trips_a_non_ascii_name() {
        let s = Scratch::new("wide-name");
        let file = s.root.join("été-✓.bin");
        let mut c_path = file.to_string_lossy().into_owned().into_bytes();
        c_path.push(0);
        let write = axle_rt_file_open(c_path.as_ptr() as *const c_char, 1);
        assert!(!write.is_null(), "a non-ASCII name opens for writing");
        // SAFETY: `write` is a live `FILE*` from this crate's own CRT, and
        // the buffer outlives the call.
        unsafe {
            let payload = b"axle";
            libc::fwrite(payload.as_ptr().cast(), 1, payload.len(), write.cast());
            libc::fclose(write.cast());
        }
        assert_eq!(
            fs::read(&file).expect("the file the wide name created"),
            b"axle"
        );
        let read = axle_rt_file_open(c_path.as_ptr() as *const c_char, 0);
        assert!(!read.is_null(), "and opens again for reading");
        // SAFETY: as above.
        unsafe { libc::fclose(read.cast()) };
    }

    #[cfg(unix)]
    #[test]
    fn test_a_directory_symlink_is_refused_by_the_descent_and_removed_as_a_link() {
        let s = Scratch::new("nofollow");
        let treasure = s.root.join("treasure");
        fs::create_dir_all(&treasure).expect("creatable scratch");
        fs::write(treasure.join("keep.txt"), b"x").expect("writable scratch");
        let holder = s.root.join("holder");
        fs::create_dir_all(&holder).expect("creatable scratch");
        if !link_dir(&treasure, &holder.join("link")) {
            eprintln!(
                "test_a_directory_symlink_is_refused_by_the_descent_and_removed_as_a_link: \
                 SKIPPED — this process may not create a directory symlink"
            );
            return;
        }

        // The root open refuses it: a caller naming the link gets the link
        // removed, never the directory behind it emptied.
        let mut link_path = CPath::empty();
        assert!(link_path.set(holder.join("link").as_os_str().as_encoded_bytes()));
        assert!(
            sys::open_dir_nofollow(&link_path).is_none(),
            "`O_NOFOLLOW` must refuse to open a symlink as a directory"
        );

        let mut holder_path = CPath::empty();
        assert!(holder_path.set(holder.as_os_str().as_encoded_bytes()));
        let dir = sys::open_dir_nofollow(&holder_path).expect("a real directory opens");

        // Classified through the descriptor as the link it is — never
        // `Directory`, which is the verdict that would make the walk descend.
        assert_ne!(
            sys::child_link_kind(&dir, b"link"),
            Kind::Directory,
            "a link must not be classified as the directory it points at"
        );
        // And the child open refuses it too, so a classification that went
        // stale between the two calls still cannot produce a descent.
        assert!(
            sys::open_child_dir_nofollow(&dir, b"link").is_none(),
            "`O_NOFOLLOW` must refuse a child symlink"
        );

        assert!(
            sys::unlink_child(&dir, b"link"),
            "the link is removed as the entry it is"
        );
        assert!(
            treasure.join("keep.txt").exists(),
            "the link's target must be untouched"
        );
    }

    /// A name the walk cannot address is refused, never truncated: an `*at`
    /// call on a cut name would unlink whichever sibling it spells.
    #[cfg(unix)]
    #[test]
    fn test_a_child_name_the_descent_cannot_address_is_refused() {
        let s = Scratch::new("badname");
        let mut dir_path = CPath::empty();
        assert!(dir_path.set(s.root.as_os_str().as_encoded_bytes()));
        let dir = sys::open_dir_nofollow(&dir_path).expect("a real directory opens");
        assert_eq!(sys::child_link_kind(&dir, b""), Kind::Missing);
        assert!(!sys::unlink_child(&dir, b""));
        // An interior NUL would end the C string early and name a prefix.
        assert!(!sys::unlink_child(&dir, b"a\0b"));
        assert!(!sys::remove_child_dir(&dir, b"a\0b"));
    }

    #[test]
    fn test_getcwd_answers_a_path_that_exists() {
        let mut buf = [0i8; 4096];
        let n = axle_rt_getcwd(buf.as_mut_ptr(), buf.len() as i64);
        assert!(n > 0, "the working directory is readable");
        let bytes: Vec<u8> = buf
            .iter()
            .take(n as usize)
            .map(|b| *b as u8)
            .collect::<Vec<u8>>();
        let text = String::from_utf8(bytes).expect("the working directory is UTF-8 here");
        assert!(
            Path::new(&text).is_dir(),
            "cwd must name a directory, got {text}"
        );
    }

    #[test]
    fn test_exe_path_answers_this_test_binary() {
        let mut buf = [0i8; 4096];
        let n = axle_rt_exe_path(buf.as_mut_ptr(), buf.len() as i64);
        assert!(n > 0, "the executable path is readable");
        let bytes: Vec<u8> = buf.iter().take(n as usize).map(|b| *b as u8).collect();
        let text = String::from_utf8(bytes).expect("the exe path is UTF-8 here");
        assert!(
            Path::new(&text).is_file(),
            "the exe path must name a file, got {text}"
        );
    }

    /// A buffer too small takes nothing at all: a caller pairing the return
    /// with the bytes would otherwise read a path naming a different file.
    ///
    /// The refusal is `DoesNotFit` and a malformed request is `Unavailable`,
    /// which is the widening this pair used to lose: both were `-1`, and a
    /// caller could not tell "pass a bigger buffer" from "there is nothing to
    /// pass it to".
    #[test]
    fn test_out_buffer_too_small_writes_nothing() {
        let mut buf = [0i8; 2];
        assert_eq!(
            axle_rt_getcwd(buf.as_mut_ptr(), buf.len() as i64),
            PathRefusal::DoesNotFit.code()
        );
        assert_eq!(buf, [0i8; 2], "a refused write leaves the buffer alone");
        assert_eq!(
            axle_rt_getcwd(ptr::null_mut(), 4096),
            PathRefusal::Unavailable.code()
        );
        assert_eq!(
            axle_rt_exe_path(ptr::null_mut(), 4096),
            PathRefusal::Unavailable.code()
        );
        assert_eq!(
            axle_rt_getcwd(buf.as_mut_ptr(), -1),
            PathRefusal::Unavailable.code()
        );
    }

    /// `chdir` answers whether it moved, checked without moving this process
    /// anywhere it was not already: the tests in this binary run in parallel
    /// and several resolve a path against the working directory, so a test
    /// that relocated it would decide their answers.
    ///
    /// `.` is the accepting half — it reaches the platform call and it
    /// succeeds — and it is what makes the two refusals below about the
    /// directory rather than about a seam wired to nothing.
    #[test]
    fn test_chdir_separates_a_directory_it_can_enter_from_one_it_cannot() {
        let s = Scratch::new("chdir");
        let here = CString::new(".").expect("a literal carries no NUL");
        assert_eq!(
            axle_rt_chdir(here.as_ptr()),
            0,
            "the directory this process is already in must be enterable",
        );
        let gone = s.c("no-such-child");
        assert_ne!(
            axle_rt_chdir(gone.as_ptr()),
            0,
            "a directory that does not exist must be refused",
        );
        assert_ne!(
            axle_rt_chdir(ptr::null()),
            0,
            "a null path is a malformed request, not a move",
        );
    }
}
