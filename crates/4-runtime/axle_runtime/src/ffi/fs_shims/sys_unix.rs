//! The unix half of the filesystem seam — POSIX calls on the NUL-terminated
//! bytes [`CPath`] already holds.
//!
//! Failures are read off each call's own return value, never off an errno
//! slot whose spelling is per-platform. What that costs is stated at
//! [`read_dir`], the one place it bites.

use std::mem::MaybeUninit;
use std::os::raw::c_char;
use std::ptr;

use crate::fs_shims::path::{CPath, MAX_PATH_BYTES};
use crate::fs_shims::{Kind, PathRefusal};

/// Mode bits for a created directory, before the process umask narrows them.
/// `mkdir(1)`'s own value, so the environment decides rather than this
/// runtime.
const DIR_MODE: libc::mode_t = 0o777;
/// Whether `byte` separates two path components. Only the slash: a backslash
/// is an ordinary character in a unix name, and splitting on it would address
/// an entry that is not the one named.
pub(super) fn is_separator(byte: u8) -> bool {
    byte == b'/'
}

/// How much of a `dirent::d_name` the walk will copy. `NAME_MAX + 1` on every
/// platform this builds for, so a real entry always fits; a name that reaches
/// the bound without a terminator is **refused**, never cut, because this walk
/// removes what it names and a cut name names a different entry.
const MAX_ENTRY_NAME_BYTES: usize = 256;

/// Where the kernel exposes this process's own executable. Linux and its
/// `procfs` compatibles; a unix without it answers through
/// [`darwin_exe_path`] or, failing both, reports the path unavailable rather
/// than falling back on a caller-controlled `argv[0]`.
const SELF_EXE_LINK: &[u8] = b"/proc/self/exe\0";

/// Whether a `stat` resolves a symlink or reports the link itself.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Links {
    /// Resolve to what the link points at.
    Follow,
    /// Report the link as the entry it is.
    Keep,
}

/// `stat` the path, resolving symlinks or not as `links` says.
fn stat_at(path: &CPath, links: Links) -> Option<libc::stat> {
    let mut raw = MaybeUninit::<libc::stat>::uninit();
    let ptr = path.as_c_bytes().as_ptr() as *const c_char;
    // SAFETY: `ptr` borrows `path`'s NUL-terminated buffer for the call, and
    // `raw` is a live `stat` the call only writes.
    let rc = unsafe {
        match links {
            Links::Follow => libc::stat(ptr, raw.as_mut_ptr()),
            Links::Keep => libc::lstat(ptr, raw.as_mut_ptr()),
        }
    };
    if rc != 0 {
        return None;
    }
    // SAFETY: a zero return means the kernel filled the whole struct.
    Some(unsafe { raw.assume_init() })
}

/// The file-type bits of a `stat`, as this module's four states.
fn kind_of(raw: &libc::stat) -> Kind {
    match raw.st_mode & libc::S_IFMT {
        libc::S_IFREG => Kind::File,
        libc::S_IFDIR => Kind::Directory,
        _ => Kind::Other,
    }
}

/// What exists at `path`, following symlinks.
pub(super) fn kind(path: &CPath) -> Kind {
    stat_at(path, Links::Follow).map_or(Kind::Missing, |raw| kind_of(&raw))
}

/// What exists at `path` **without** following symlinks — so a link answers
/// [`Kind::Other`] whatever it points at, which is what makes the recursive
/// remove unlink the link instead of walking into its target.
pub(super) fn link_kind(path: &CPath) -> Kind {
    stat_at(path, Links::Keep).map_or(Kind::Missing, |raw| kind_of(&raw))
}

/// Modification time in milliseconds since the Unix epoch, following
/// symlinks. `None` when the path cannot be stat-ed.
///
/// Saturating: a wrapped product would report a plausible timestamp for an
/// absurd one. The caller clamps a negative result at the epoch.
pub(super) fn mtime_millis(path: &CPath) -> Option<i64> {
    let raw = stat_at(path, Links::Follow)?;
    // Widened because `time_t` is 32-bit on some targets; the sub-second
    // field is clamped to its declared range so nonsense there cannot move
    // the second count.
    let secs = raw.st_mtime as i64;
    let nanos = (raw.st_mtime_nsec as i64).clamp(0, 999_999_999);
    Some(secs.saturating_mul(1_000).saturating_add(nanos / 1_000_000))
}

/// Create the directory at `path`; its parent must exist. `true` when it was
/// created; an existing directory is the platform's own failure.
pub(super) fn create_dir(path: &CPath) -> bool {
    // SAFETY: `path`'s buffer is NUL-terminated and outlives the call, which
    // only reads it.
    unsafe { libc::mkdir(path.as_c_bytes().as_ptr() as *const c_char, DIR_MODE) == 0 }
}

/// Unlink whatever `path` names, provided it is not a directory. A symlink is
/// removed as the link it is, never followed.
pub(super) fn remove_entry(path: &CPath) -> bool {
    // SAFETY: as in `create_dir`.
    unsafe { libc::unlink(path.as_c_bytes().as_ptr() as *const c_char) == 0 }
}

/// Remove the directory at `path`, which must already be empty.
pub(super) fn remove_empty_dir(path: &CPath) -> bool {
    // SAFETY: as in `create_dir`.
    unsafe { libc::rmdir(path.as_c_bytes().as_ptr() as *const c_char) == 0 }
}

/// Move this process's working directory to `path`. `true` when it moved.
pub(super) fn set_current_dir(path: &CPath) -> bool {
    // SAFETY: as in `create_dir`.
    unsafe { libc::chdir(path.as_c_bytes().as_ptr() as *const c_char) == 0 }
}

/// Fill `out` with this process's working directory, or say why not.
pub(super) fn current_dir(out: &mut CPath) -> Result<(), PathRefusal> {
    let mut buf = [0u8; MAX_PATH_BYTES + 1];
    // SAFETY: `buf` is a live array of exactly the length passed.
    let got = unsafe { libc::getcwd(buf.as_mut_ptr() as *mut c_char, buf.len()) };
    if got.is_null() {
        // `getcwd` fails with `ERANGE` for a directory longer than the buffer
        // and with everything else for a directory it cannot read. Read off
        // the return value alone (this module takes no errno), so the two
        // collapse onto the bound — the reading that sends a caller to the
        // limit, which is the one this runtime sets and can raise.
        return Err(PathRefusal::TooLong);
    }
    // No terminator is a refusal, not a zero-length path: `out.set(&[])`
    // succeeds, and the caller reads a successful empty cwd rather than the
    // failure that actually happened.
    let Some(len) = buf.iter().position(|b| *b == 0) else {
        return Err(PathRefusal::Unavailable);
    };
    fill(out, buf.get(..len))
}

/// Put `bytes` in `out`, or say why not. A unix path is bytes, so the only
/// refusal here is length — `PathRefusal::NotUtf8` is unreachable on this
/// platform and stated as such rather than left to look possible.
fn fill(out: &mut CPath, bytes: Option<&[u8]>) -> Result<(), PathRefusal> {
    let Some(bytes) = bytes else {
        return Err(PathRefusal::Unavailable);
    };
    if out.set(bytes) {
        Ok(())
    } else {
        Err(PathRefusal::TooLong)
    }
}

/// Fill `out` with this process's executable path, or say why not.
///
/// Two sources, tried in order, because the unixes disagree about where the
/// answer lives: the `procfs` link, then Darwin's dynamic-loader query. A
/// platform answering through neither reports unavailable — `argv[0]` is not a
/// third source, being whatever the caller chose to pass.
pub(super) fn current_exe(out: &mut CPath) -> Result<(), PathRefusal> {
    let mut buf = [0u8; MAX_PATH_BYTES + 1];
    if let Some(len) = procfs_exe_path(&mut buf) {
        return fill(out, buf.get(..len));
    }
    match darwin_exe_path(&mut buf) {
        Some(len) => fill(out, buf.get(..len)),
        // Neither mechanism answered: no `procfs`, and not a platform whose
        // `sysctl` discloses it. The platform is refusing, not the bound.
        None => Err(PathRefusal::Unavailable),
    }
}

/// Read `/proc/self/exe`. `None` where there is no `procfs`, which is not an
/// error — it is the whole reason [`darwin_exe_path`] exists.
fn procfs_exe_path(buf: &mut [u8; MAX_PATH_BYTES + 1]) -> Option<usize> {
    // SAFETY: `SELF_EXE_LINK` is NUL-terminated, `buf` is live, and
    // `buf.len()` bounds the write.
    let got = unsafe {
        libc::readlink(
            SELF_EXE_LINK.as_ptr() as *const c_char,
            buf.as_mut_ptr() as *mut c_char,
            buf.len(),
        )
    };
    let len = usize::try_from(got).ok()?;
    // `readlink` writes no terminator and reports a full buffer for a target
    // it cut; a cut path names a different file.
    (len < buf.len()).then_some(len)
}

/// Darwin's own answer: the dynamic loader knows the image it loaded, and
/// there is no `procfs` to ask. `0` is success; anything else means the
/// buffer was short, which this module treats as a refusal rather than a cut.
#[cfg(target_vendor = "apple")]
fn darwin_exe_path(buf: &mut [u8; MAX_PATH_BYTES + 1]) -> Option<usize> {
    extern "C" {
        fn _NSGetExecutablePath(buf: *mut c_char, size: *mut u32) -> i32;
    }
    let mut size = u32::try_from(buf.len()).unwrap_or(0);
    // SAFETY: `buf` is live and `size` describes it; the call writes at most
    // `size` bytes and reports the size it needed through the same slot.
    let rc = unsafe { _NSGetExecutablePath(buf.as_mut_ptr() as *mut c_char, &mut size) };
    if rc != 0 {
        return None;
    }
    // The call writes a NUL-terminated path but reports no length.
    buf.iter().position(|b| *b == 0)
}

/// The unixes with neither source answer nothing, and say so here rather than
/// at a link error.
#[cfg(not(target_vendor = "apple"))]
fn darwin_exe_path(_buf: &mut [u8; MAX_PATH_BYTES + 1]) -> Option<usize> {
    None
}

// ─── The pinned descent ─────────────────────────────────────────────────

/// One open directory, held for as long as the walk is inside it.
///
/// The descriptor is the whole point. A walk that classifies a child with
/// `lstat` and then opens it **by path** asks two questions about two
/// different moments: someone able to write in the tree can put a symlink
/// where the real subdirectory was between them, and the second call follows
/// it. Every question below is asked *of the descriptor* instead — `openat`,
/// `fstatat`, `unlinkat` — so the name is resolved once, by the kernel,
/// relative to a directory this process already holds.
///
/// It also removes the walk's dependence on path length: a descent addressed
/// by descriptor never builds the concatenated path, so [`MAX_PATH_BYTES`]
/// bounds the caller's argument and not the depth reachable under it.
pub(super) struct DirHandle {
    fd: libc::c_int,
}

impl Drop for DirHandle {
    fn drop(&mut self) {
        // SAFETY: `fd` came from `open`/`openat` below, is owned by this
        // value, and nothing uses it after the drop.
        unsafe { libc::close(self.fd) };
    }
}

/// `O_DIRECTORY | O_NOFOLLOW` — open it only if it is a directory, and only
/// if the name is not a symlink. Both halves are refusals the kernel makes
/// atomically with the open, which is what a separate classification cannot
/// do. `O_CLOEXEC` so a concurrent `exec` in another thread does not inherit
/// the descent's descriptors.
const OPEN_DIR_FLAGS: libc::c_int = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW;

/// Open the directory `path` names, refusing a symlink and anything that is
/// not a directory.
pub(super) fn open_dir_nofollow(path: &CPath) -> Option<DirHandle> {
    // SAFETY: `path`'s buffer is NUL-terminated and outlives the call, which
    // only reads it.
    let fd = unsafe {
        libc::open(
            path.as_c_bytes().as_ptr() as *const c_char,
            OPEN_DIR_FLAGS | libc::O_CLOEXEC,
        )
    };
    (fd >= 0).then_some(DirHandle { fd })
}

/// Open the child directory `name` of `parent`, refusing a symlink.
///
/// The name is resolved by the kernel against `parent`'s descriptor, so what
/// opens is a child of the directory this walk is standing in — not of
/// whatever the equivalent path spells by the time the call runs.
pub(super) fn open_child_dir_nofollow(parent: &DirHandle, name: &[u8]) -> Option<DirHandle> {
    let name = EntryName::new(name)?;
    // SAFETY: `parent.fd` is live for the borrow, and `name` is a
    // NUL-terminated buffer that outlives the call.
    let fd = unsafe { libc::openat(parent.fd, name.as_ptr(), OPEN_DIR_FLAGS | libc::O_CLOEXEC) };
    (fd >= 0).then_some(DirHandle { fd })
}

/// What `name` is inside `dir`, without following a link.
pub(super) fn child_link_kind(dir: &DirHandle, name: &[u8]) -> Kind {
    let Some(name) = EntryName::new(name) else {
        return Kind::Missing;
    };
    let mut raw = MaybeUninit::<libc::stat>::uninit();
    // SAFETY: `dir.fd` is live, `name` is NUL-terminated and outlives the
    // call, and `raw` is a live `stat` the call only writes.
    let rc = unsafe {
        libc::fstatat(
            dir.fd,
            name.as_ptr(),
            raw.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    };
    if rc != 0 {
        return Kind::Missing;
    }
    // SAFETY: `fstatat` returned 0, so it wrote the whole struct.
    kind_of(&unsafe { raw.assume_init() })
}

/// Unlink `name` inside `dir`, provided it is not a directory. A symlink is
/// removed as the link it is.
pub(super) fn unlink_child(dir: &DirHandle, name: &[u8]) -> bool {
    remove_child(dir, name, 0)
}

/// Remove the child directory `name` of `dir`, which must already be empty.
pub(super) fn remove_child_dir(dir: &DirHandle, name: &[u8]) -> bool {
    remove_child(dir, name, libc::AT_REMOVEDIR)
}

/// The shared body of the two removals — one call, one flag apart.
fn remove_child(dir: &DirHandle, name: &[u8], flags: libc::c_int) -> bool {
    let Some(name) = EntryName::new(name) else {
        return false;
    };
    // SAFETY: `dir.fd` is live and `name` is NUL-terminated for the call.
    unsafe { libc::unlinkat(dir.fd, name.as_ptr(), flags) == 0 }
}

/// Call `visit` with each entry name in `dir` (`.` and `..` excluded).
/// `visit` returns `false` to stop early; `false` here means the directory
/// could not be listed at all.
///
/// The stream is opened on a **duplicate** descriptor: `fdopendir` takes
/// ownership of the one it is given and `closedir` closes it, which would
/// leave the caller's [`DirHandle`] holding a closed number that a later
/// `openat` could reuse for an unrelated file.
///
/// A listing that breaks mid-way is indistinguishable from one that ended —
/// `readdir` reports both as null — so this answers `true`, and the failure
/// surfaces one step later at the removal of a directory that still holds
/// entries. A partial listing therefore cannot make a removal claim success.
pub(super) fn read_dir_in(dir: &DirHandle, visit: &mut dyn FnMut(&[u8]) -> bool) -> bool {
    // SAFETY: `dir.fd` is live; the duplicate is handed to `fdopendir`, which
    // takes it, and `closedir` releases it on every exit below.
    let dup = unsafe { libc::dup(dir.fd) };
    if dup < 0 {
        return false;
    }
    // The stream starts wherever the duplicate's offset was — `dup` shares
    // the open file description, and a previous listing left it at the end.
    // SAFETY: `dup` is a live descriptor on a directory.
    unsafe { libc::lseek(dup, 0, libc::SEEK_SET) };
    // SAFETY: `dup` is a live directory descriptor the stream takes over.
    let stream = unsafe { libc::fdopendir(dup) };
    if stream.is_null() {
        // SAFETY: `fdopendir` did not take the descriptor, so it is still
        // ours to close.
        unsafe { libc::close(dup) };
        return false;
    }
    let mut name = [0u8; MAX_ENTRY_NAME_BYTES];
    loop {
        // SAFETY: `stream` is live; the entry is owned by it and valid until
        // the next `readdir`, which is the next iteration.
        let entry = unsafe { libc::readdir(stream) };
        if entry.is_null() {
            break;
        }
        // SAFETY: as in the byte-copy below `read_dir`'s own loop — POSIX
        // guarantees `d_name` is NUL-terminated within the record.
        let raw = unsafe { ptr::addr_of!((*entry).d_name) } as *const u8;
        // SAFETY: `raw` is the live record's `d_name`, NUL-terminated within
        // it, and is not used past this call.
        let Some(len) = (unsafe { copy_entry_name(raw, &mut name) }) else {
            // A name that filled the buffer without a terminator is skipped,
            // not truncated: acting on a cut name would unlink whichever
            // sibling it happens to spell. Skipping leaves the entry in
            // place, so the parent's removal fails and the walk reports
            // failure — the direction this whole module runs in.
            continue;
        };
        let Some(bytes) = name.get(..len) else { break };
        if bytes == b"." || bytes == b".." {
            continue;
        }
        if !visit(bytes) {
            break;
        }
    }
    // SAFETY: `stream` is the live stream opened above and is not used after;
    // closing it releases `dup`.
    unsafe { libc::closedir(stream) };
    true
}

/// One entry name, NUL-terminated so it can be handed to an `*at` call.
///
/// A name arrives from `readdir` as bytes without a terminator, and every
/// call below takes a C string. Copied into a fixed buffer rather than
/// allocated: this sits on each frame of a bounded recursion, and the walk
/// allocates nothing by contract.
struct EntryName {
    buf: [u8; MAX_ENTRY_NAME_BYTES + 1],
}

impl EntryName {
    /// `None` when the name does not fit or carries an interior NUL — either
    /// way it names something this walk will not address, and refusing leaves
    /// the entry in place for the parent's removal to fail on.
    fn new(name: &[u8]) -> Option<EntryName> {
        if name.is_empty() || name.len() > MAX_ENTRY_NAME_BYTES || name.contains(&0) {
            return None;
        }
        let mut buf = [0u8; MAX_ENTRY_NAME_BYTES + 1];
        buf.get_mut(..name.len())?.copy_from_slice(name);
        Some(EntryName { buf })
    }

    fn as_ptr(&self) -> *const c_char {
        self.buf.as_ptr() as *const c_char
    }
}

/// Copy a `d_name` into `out`, stopping at its terminator. `None` when the
/// bound is reached without one.
///
/// # Safety
///
/// `raw` points at a NUL-terminated `d_name` inside a live `dirent` record.
unsafe fn copy_entry_name(raw: *const u8, out: &mut [u8; MAX_ENTRY_NAME_BYTES]) -> Option<usize> {
    let mut len = 0usize;
    while len < MAX_ENTRY_NAME_BYTES {
        // SAFETY: `len` is below `d_name`'s declared length, and every byte
        // up to the terminator is inside the record.
        let byte = unsafe { *raw.add(len) };
        if byte == 0 {
            return Some(len);
        }
        *out.get_mut(len)? = byte;
        len += 1;
    }
    None
}
