//! The descriptors a spawn opens, and the file actions that hand the child's
//! ends to it.
//!
//! Entry: nothing — every value here is created by this module. Exit: two
//! owning types. A [`Fd`] closes on drop and a [`FileActions`] destroys its
//! list on drop, so an error path that returns early between two of these
//! calls leaves nothing open behind it.

use core::mem::MaybeUninit;
use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_int};

use super::{errno, SpawnRefusal};

extern "C" {
    /// Make the child `chdir` between the fork and the exec.
    ///
    /// Not in POSIX, and `libc` declares it for only some of the systems that
    /// have it, so the seam declares it once with the same signature. glibc,
    /// musl, macOS, the BSDs and the Solaris family all export this name.
    fn posix_spawn_file_actions_addchdir_np(
        actions: *mut libc::posix_spawn_file_actions_t,
        path: *const c_char,
    ) -> c_int;
}

/// A descriptor this module owns. Closed on drop.
pub(super) struct Fd(c_int);

impl Fd {
    /// The raw descriptor, for one platform call. Not an ownership transfer.
    pub(super) fn raw(&self) -> c_int {
        self.0
    }
}

impl Drop for Fd {
    fn drop(&mut self) {
        // SAFETY: `self.0` is a descriptor this type owns and closes exactly
        // once, since `Fd` is neither `Copy` nor `Clone`.
        unsafe {
            libc::close(self.0);
        }
    }
}

/// The two ends of a fresh pipe, as (the parent's read end, the child's write
/// end), both close-on-exec.
///
/// Close-on-exec on the *child's* end too, not only the parent's: the child
/// receives its end through a `dup2` file action, and `dup2` clears the flag
/// on the copy it makes. Without the flag the child would also inherit the
/// other pipe's ends, and a reader that holds a live write end never sees
/// end-of-file.
pub(super) fn pipe() -> Result<(Fd, Fd), SpawnRefusal> {
    let mut ends = [0 as c_int; 2];
    // SAFETY: `pipe` writes exactly two descriptors into the array it is
    // handed, and the array is a live local of that length.
    let created = unsafe { libc::pipe(ends.as_mut_ptr()) };
    if created != 0 {
        return Err(SpawnRefusal::Os {
            step: "pipe",
            code: errno(),
        });
    }
    let read = Fd(ends[0]);
    let write = Fd(ends[1]);
    set_close_on_exec(&read)?;
    set_close_on_exec(&write)?;
    Ok((read, write))
}

fn set_close_on_exec(fd: &Fd) -> Result<(), SpawnRefusal> {
    // SAFETY: `fd` is open and owned by the caller for the duration of this
    // call; the flag word is passed by value.
    let set = unsafe { libc::fcntl(fd.raw(), libc::F_SETFD, libc::FD_CLOEXEC) };
    if set < 0 {
        return Err(SpawnRefusal::Os {
            step: "pipe",
            code: errno(),
        });
    }
    Ok(())
}

/// The `posix_spawn` file-action list, destroyed on drop.
pub(super) struct FileActions {
    raw: libc::posix_spawn_file_actions_t,
    /// Paths handed to the actions, kept alive until the spawn has run.
    ///
    /// POSIX leaves it unspecified whether an implementation copies the path
    /// it is given, so the seam holds its own copy rather than depending on
    /// the answer.
    paths: Vec<CString>,
}

impl FileActions {
    pub(super) fn new() -> Result<FileActions, SpawnRefusal> {
        let mut raw = MaybeUninit::<libc::posix_spawn_file_actions_t>::uninit();
        // SAFETY: the call initialises the object it is handed, and the
        // pointer is to a live local.
        let started = unsafe { libc::posix_spawn_file_actions_init(raw.as_mut_ptr()) };
        if started != 0 {
            return Err(SpawnRefusal::Os {
                step: "file actions",
                code: started,
            });
        }
        Ok(FileActions {
            // SAFETY: initialised by the call above. The object holds no
            // pointer into itself, so moving it here is not observable.
            raw: unsafe { raw.assume_init() },
            paths: Vec::new(),
        })
    }

    /// Give the child `to` as a copy of `from`. The `dup2` also clears the
    /// close-on-exec flag on the copy, which is what lets the child keep it.
    pub(super) fn redirect(&mut self, from: c_int, to: c_int) -> Result<(), SpawnRefusal> {
        // SAFETY: `self.raw` is an initialised action list, and the two
        // descriptors are passed by value.
        let added = unsafe { libc::posix_spawn_file_actions_adddup2(&mut self.raw, from, to) };
        self.check(added)
    }

    /// Open `path` as the child's descriptor `target`.
    pub(super) fn open(
        &mut self,
        target: c_int,
        path: &str,
        flags: c_int,
    ) -> Result<(), SpawnRefusal> {
        let owned = CString::new(path).map_err(|_| SpawnRefusal::Unrepresentable("a path"))?;
        // SAFETY: `self.raw` is initialised, and `owned` outlives the spawn
        // because it is moved into `self.paths` immediately below.
        let added = unsafe {
            libc::posix_spawn_file_actions_addopen(&mut self.raw, target, owned.as_ptr(), flags, 0)
        };
        self.paths.push(owned);
        self.check(added)
    }

    /// Make the child change directory before it execs.
    pub(super) fn chdir(&mut self, dir: &CStr) -> Result<(), SpawnRefusal> {
        // SAFETY: `self.raw` is initialised; `dir` is NUL-terminated and
        // outlives the spawn, since the caller holds the owning `CString`.
        let added = unsafe { posix_spawn_file_actions_addchdir_np(&mut self.raw, dir.as_ptr()) };
        self.check(added)
    }

    /// The list, for the spawn that consumes it.
    pub(super) fn as_ptr(&self) -> *const libc::posix_spawn_file_actions_t {
        &self.raw
    }

    fn check(&self, code: c_int) -> Result<(), SpawnRefusal> {
        if code == 0 {
            Ok(())
        } else {
            Err(SpawnRefusal::Os {
                step: "file actions",
                code,
            })
        }
    }
}

impl Drop for FileActions {
    fn drop(&mut self) {
        // SAFETY: `self.raw` was initialised in `new` and is destroyed once.
        unsafe {
            libc::posix_spawn_file_actions_destroy(&mut self.raw);
        }
    }
}
