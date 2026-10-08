//! The unix half of [`super`]'s platform seam: `mmap` reserves, `mprotect`
//! commits and re-protects, `madvise` gives pages back.

use core::ptr::NonNull;

/// `mmap` a `PROT_NONE` region, answering a base the caller owns.
pub(super) fn reserve(bytes: usize) -> Option<NonNull<u8>> {
    // SAFETY: a fresh anonymous private mapping; no address is hinted, so
    // the kernel picks one, and no file or fd is involved.
    let ptr = unsafe {
        libc::mmap(
            core::ptr::null_mut(),
            bytes,
            libc::PROT_NONE,
            libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
            -1,
            0,
        )
    };
    if ptr == libc::MAP_FAILED {
        return None;
    }
    // SAFETY: `mmap` returned a non-null mapping of `bytes`.
    NonNull::new(ptr.cast::<u8>())
}

/// Make `[at, at + bytes)` readable and writable.
pub(super) fn commit(at: *mut u8, bytes: usize) -> bool {
    // SAFETY: `at` names a range inside a mapping this crate owns, and the
    // length is page-aligned by `StackLayout`.
    unsafe { libc::mprotect(at.cast(), bytes, libc::PROT_READ | libc::PROT_WRITE) == 0 }
}

/// The runtime's fault handler grows a unix stack; the kernel keeps no
/// record of it to consult.
pub(super) const PLATFORM_GROWS_STACKS: bool = false;

/// Give `[at, at + bytes)` back to the kernel and make it unreadable again.
///
/// `MADV_DONTNEED` is what releases the resident pages, and `PROT_NONE` is
/// what turns the next touch into the fault the growth path answers. The
/// range may hold pages that were never committed; neither call minds.
pub(super) fn decommit(at: *mut u8, bytes: usize) -> bool {
    // SAFETY: as in `commit`; the range is inside this crate's mapping and
    // holds no live frame — the pool resets only a finished task's stack.
    unsafe {
        libc::madvise(at.cast(), bytes, libc::MADV_DONTNEED) == 0
            && libc::mprotect(at.cast(), bytes, libc::PROT_NONE) == 0
    }
}

/// Nothing to arm: the `PROT_NONE` page below the committed top already is
/// the page a descent faults in.
pub(super) fn arm_growth(_top: *mut u8, _page: usize) -> bool {
    true
}

/// The runtime grows the stack down to the terminal guard, so that is the
/// limit a context records.
pub(super) fn described_limit(_top: usize, floor: usize) -> usize {
    floor
}

/// Unmap a whole reservation.
///
/// # Safety
/// `base` and `bytes` must be the pair [`reserve`] returned.
pub(super) unsafe fn release(base: NonNull<u8>, bytes: usize) {
    // SAFETY: the caller states the pairing, and `Stack::drop` is its one
    // caller.
    unsafe { libc::munmap(base.as_ptr().cast(), bytes) };
}

/// The platform page size, or a conservative 4 KiB when the query fails.
pub(super) fn page_size() -> usize {
    // SAFETY: `sysconf` takes an integer selector and touches no memory.
    let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    if page <= 0 {
        return 4096;
    }
    page as usize
}
