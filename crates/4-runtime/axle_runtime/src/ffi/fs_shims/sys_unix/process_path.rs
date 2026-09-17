//! The two paths that describe the process rather than a file, and the move
//! of the working directory that changes what a relative one means.
//!
//! Split from the rest of the unix half the way the Windows counterpart is:
//! these answer about the process rather than about a path, and the
//! executable's own path is the one answer whose source differs between the
//! unixes.

use std::os::raw::c_char;

use crate::fs_shims::path::{CPath, MAX_PATH_BYTES};
use crate::fs_shims::PathRefusal;

/// Where the kernel exposes this process's own executable. Linux and its
/// `procfs` compatibles; a unix without it answers through
/// [`darwin_exe_path`] or, failing both, reports the path unavailable rather
/// than falling back on a caller-controlled `argv[0]`.
const SELF_EXE_LINK: &[u8] = b"/proc/self/exe\0";

/// Move this process's working directory to `path`. `true` when it moved.
pub(in crate::fs_shims) fn set_current_dir(path: &CPath) -> bool {
    // SAFETY: `as_c_bytes` includes the terminator the call reads to, and the
    // buffer outlives the call.
    unsafe { libc::chdir(path.as_c_bytes().as_ptr() as *const c_char) == 0 }
}

/// Fill `out` with this process's working directory, or say why not.
pub(in crate::fs_shims) fn current_dir(out: &mut CPath) -> Result<(), PathRefusal> {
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
pub(in crate::fs_shims) fn current_exe(out: &mut CPath) -> Result<(), PathRefusal> {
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
