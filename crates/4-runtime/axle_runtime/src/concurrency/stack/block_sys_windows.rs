//! The Windows half of [`super`]'s platform seam: `VirtualAlloc` reserves and
//! commits, `VirtualFree` decommits and releases, and a `PAGE_GUARD` page is
//! what hands growth to the memory manager.

use core::ffi::c_void;
use core::ptr::NonNull;

const MEM_COMMIT: u32 = 0x0000_1000;
const MEM_RESERVE: u32 = 0x0000_2000;
const MEM_DECOMMIT: u32 = 0x0000_4000;
const MEM_RELEASE: u32 = 0x0000_8000;
const PAGE_NOACCESS: u32 = 0x01;
const PAGE_READWRITE: u32 = 0x04;
const PAGE_GUARD: u32 = 0x100;

extern "system" {
    fn VirtualAlloc(at: *mut c_void, bytes: usize, kind: u32, protect: u32) -> *mut c_void;
    fn VirtualFree(at: *mut c_void, bytes: usize, kind: u32) -> i32;
    fn GetSystemInfo(info: *mut u8);
}

/// The memory manager grows a stack the TEB describes, so the runtime
/// learns the committed boundary from the TEB after the fact.
pub(super) const PLATFORM_GROWS_STACKS: bool = true;

/// Reserve a region with no access and no commit.
pub(super) fn reserve(bytes: usize) -> Option<NonNull<u8>> {
    // SAFETY: a fresh reservation with no address hint; nothing is
    // committed, so the returned pointer owns no pages yet.
    let ptr = unsafe { VirtualAlloc(core::ptr::null_mut(), bytes, MEM_RESERVE, PAGE_NOACCESS) };
    NonNull::new(ptr.cast::<u8>())
}

/// Commit `[at, at + bytes)` readable and writable.
pub(super) fn commit(at: *mut u8, bytes: usize) -> bool {
    // SAFETY: `at` names a range inside a reservation this crate owns, and
    // `VirtualAlloc` commits it in place when it already lies inside one.
    !unsafe { VirtualAlloc(at.cast(), bytes, MEM_COMMIT, PAGE_READWRITE) }.is_null()
}

/// Decommit `[at, at + bytes)`: the pages leave the working set and the
/// commit charge, and the range is reserved-only again. Decommitting a page
/// that was never committed is not an error.
pub(super) fn decommit(at: *mut u8, bytes: usize) -> bool {
    // SAFETY: as in `commit`; the range is inside this crate's reservation
    // and holds no live frame — the pool resets only a finished task's stack.
    unsafe { VirtualFree(at.cast(), bytes, MEM_DECOMMIT) != 0 }
}

/// Commit the page directly below `top` as a `PAGE_GUARD` page: its first
/// touch is what the memory manager answers, for a stack the TEB describes,
/// by committing it and guarding the next page down.
pub(super) fn arm_growth(top: *mut u8, page: usize) -> bool {
    let guard = (top as usize - page) as *mut c_void;
    // SAFETY: `[top - page, top)` lies inside a reservation this crate owns:
    // every layout keeps two uncommitted pages below its initial commit.
    !unsafe { VirtualAlloc(guard, page, MEM_COMMIT, PAGE_READWRITE | PAGE_GUARD) }.is_null()
}

/// The committed top: the memory manager takes `StackLimit` as the lowest
/// committed address, and the guard page lies right below it.
pub(super) fn described_limit(top: usize, _floor: usize) -> usize {
    top
}

/// Release a whole reservation.
///
/// # Safety
/// `base` must be the pair [`reserve`] returned.
pub(super) unsafe fn release(base: NonNull<u8>, _bytes: usize) {
    // SAFETY: the caller states the pairing; `MEM_RELEASE` frees the whole
    // reservation, which is why the length argument is zero.
    unsafe { VirtualFree(base.as_ptr().cast(), 0, MEM_RELEASE) };
}

/// Bytes of the buffer `GetSystemInfo` fills: larger than `SYSTEM_INFO` on every
/// target, so the call cannot write past it.
const SYSTEM_INFO_BUFFER_BYTES: usize = 64;

/// Byte range of `SYSTEM_INFO::dwPageSize`, the `u32` right after the
/// architecture union.
const PAGE_SIZE_FIELD: core::ops::Range<usize> = 4..8;

/// The page size assumed when the query reports none.
const FALLBACK_PAGE_BYTES: usize = 4096;

/// The platform page size, or a conservative 4 KiB when the query fails.
pub(super) fn page_size() -> usize {
    // A fixed buffer rather than a transcribed `SYSTEM_INFO`: `GetSystemInfo`
    // fills the whole struct, so a shorter declaration would overflow inside
    // the call.
    let mut info = [0u8; SYSTEM_INFO_BUFFER_BYTES];
    // SAFETY: `info` is `SYSTEM_INFO_BUFFER_BYTES` long, larger than `SYSTEM_INFO` on
    // every target, so the call writes inside it.
    unsafe { GetSystemInfo(info.as_mut_ptr()) };
    let mut field = [0u8; 4];
    field.copy_from_slice(&info[PAGE_SIZE_FIELD]);
    let page = u32::from_ne_bytes(field) as usize;
    if page == 0 {
        return FALLBACK_PAGE_BYTES;
    }
    page
}
