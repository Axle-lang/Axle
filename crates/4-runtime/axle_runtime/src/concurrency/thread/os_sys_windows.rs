//! The Windows half of the OS-thread seam ([`super`]): `CreateThread` and the
//! handle it answers.

use core::ffi::c_void;

use crate::win32;

// kernel32, already on every Axle program's link line. Declared here
// rather than taken from a crate, so the seam has no dependency of its
// own to keep in step; the calls another seam shares are in `win32`.
extern "system" {
    fn CreateThread(
        attrs: *mut c_void,
        stack_bytes: usize,
        start: unsafe extern "system" fn(*mut c_void) -> u32,
        param: *mut c_void,
        flags: u32,
        thread_id: *mut u32,
    ) -> *mut c_void;
    fn GetCurrentThread() -> *mut c_void;
    fn GetModuleHandleA(name: *const u8) -> *mut c_void;
    fn GetProcAddress(module: *mut c_void, name: *const u8) -> *mut c_void;
}

/// Makes `CreateThread` read `dwStackSize` as the **reserve**.
///
/// Without it the argument is the initial *commit*, charging
/// [`super::STACK_BYTES`] of pagefile per thread up front. `std` passes it
/// too.
const STACK_SIZE_PARAM_IS_A_RESERVATION: u32 = 0x0001_0000;

/// A live thread's handle. Closed by `join` or `detach`, never twice.
pub(super) struct Thread(*mut c_void);

// SAFETY: a Windows thread handle is a process-wide kernel object; the
// runtime moves one to whichever thread joins it, and only ever one.
unsafe impl Send for Thread {}

pub(super) fn create(payload: *mut c_void) -> Option<Thread> {
    // SAFETY: `entry` matches the signature `CreateThread` expects and
    // `payload` is the pointer it hands straight back to it.
    let handle = unsafe {
        CreateThread(
            std::ptr::null_mut(),
            super::STACK_BYTES,
            entry,
            payload,
            STACK_SIZE_PARAM_IS_A_RESERVATION,
            std::ptr::null_mut(),
        )
    };
    (!handle.is_null()).then_some(Thread(handle))
}

unsafe extern "system" fn entry(param: *mut c_void) -> u32 {
    // SAFETY: `param` is the pointer `create` was given, once.
    unsafe { super::run_erased(param) };
    0
}

impl Thread {
    pub(super) fn join(self) {
        // SAFETY: `self.0` is a live handle this owns; the wait
        // returns once the thread has finished.
        unsafe {
            win32::WaitForSingleObject(self.0, win32::INFINITE);
            win32::CloseHandle(self.0);
        }
    }

    pub(super) fn detach(self) {
        // Closing the handle does not stop the thread — it drops this
        // side's reference and lets the kernel reclaim it at exit.
        // SAFETY: `self.0` is a live handle this owns.
        unsafe { win32::CloseHandle(self.0) };
    }
}

/// `SetThreadDescription`, looked up at run time rather than imported.
///
/// Not every import library carries it, and an older `windows-gnu` toolchain
/// would fail to *link* over a thread's display name; looked up, an older host
/// just leaves threads unnamed.
type SetThreadDescriptionFn = unsafe extern "system" fn(*mut c_void, *const u16) -> i32;

fn set_thread_description() -> Option<SetThreadDescriptionFn> {
    // SAFETY: both names are NUL-terminated literals, and the returned
    // address — when non-null — is the documented entry point, whose
    // signature is transcribed above.
    unsafe {
        let module = GetModuleHandleA(c"kernel32.dll".as_ptr().cast());
        if module.is_null() {
            return None;
        }
        let proc = GetProcAddress(module, c"SetThreadDescription".as_ptr().cast());
        (!proc.is_null()).then(|| std::mem::transmute::<*mut c_void, SetThreadDescriptionFn>(proc))
    }
}

pub(super) fn set_current_name(name: &str) {
    let Some(set_name) = set_thread_description() else {
        return;
    };
    let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: `wide` is NUL-terminated and outlives the call. A failure
    // is ignored: a thread without a name is a debugging inconvenience,
    // never a correctness question.
    unsafe { set_name(GetCurrentThread(), wide.as_ptr()) };
}
