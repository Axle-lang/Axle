//! The unix half of the OS-thread seam ([`super`]): `pthread_create` and the
//! thread it answers.

use core::ffi::c_void;
use core::mem::MaybeUninit;

/// A live thread's id. Joined or detached exactly once.
pub(super) struct Thread(libc::pthread_t);

// SAFETY: a `pthread_t` may be joined from any thread, and the runtime
// moves one to whichever thread joins it — only ever one.
unsafe impl Send for Thread {}

pub(super) fn create(payload: *mut c_void) -> Option<Thread> {
    // SAFETY: `pthread_attr_t` is a plain C struct for which all-zero
    // bytes are a valid (if meaningless) value; nothing reads it before
    // `pthread_attr_init` below fills it in.
    let mut attr: libc::pthread_attr_t = unsafe { std::mem::zeroed() };
    // SAFETY: `attr` is a fresh value this owns for the whole call;
    // every entry point below is documented to take an initialised one.
    unsafe {
        if libc::pthread_attr_init(&mut attr) != 0 {
            return None;
        }
        // A refusal leaves the platform default: a smaller stack beats no
        // thread at all.
        let _ = libc::pthread_attr_setstacksize(&mut attr, super::STACK_BYTES);
    }
    // Uninitialised rather than a literal: `pthread_t` is an integer on glibc
    // and macOS and a pointer on musl, so no one literal spells an empty one.
    let mut tid = MaybeUninit::<libc::pthread_t>::uninit();
    // SAFETY: `entry` matches the signature `pthread_create` expects
    // and `payload` is the pointer it hands straight back to it; `tid` is
    // live for the call, which writes it on success.
    let rc = unsafe { libc::pthread_create(tid.as_mut_ptr(), &attr, entry, payload) };
    // SAFETY: `attr` was initialised above and is not used again.
    unsafe { libc::pthread_attr_destroy(&mut attr) };
    if rc != 0 {
        return None;
    }
    // SAFETY: a zero return means `pthread_create` wrote the new thread's id.
    Some(Thread(unsafe { tid.assume_init() }))
}

/// `pthread_create` takes a **safe** `extern "C"` pointer, so this is
/// not `unsafe fn`: the obligation is discharged inside the body, on
/// the one argument the platform hands straight back from `create`.
extern "C" fn entry(param: *mut c_void) -> *mut c_void {
    // SAFETY: `param` is the pointer `create` was given, once.
    unsafe { super::run_erased(param) };
    std::ptr::null_mut()
}

impl Thread {
    pub(super) fn join(self) {
        // SAFETY: `self.0` was created here and is joined once.
        unsafe { libc::pthread_join(self.0, std::ptr::null_mut()) };
    }

    pub(super) fn detach(self) {
        // SAFETY: as in `join` — detaching instead hands the thread's
        // own bookkeeping to the platform to reclaim when it ends.
        unsafe { libc::pthread_detach(self.0) };
    }
}

pub(super) fn set_current_name(name: &str) {
    // Linux caps the name at 16 bytes including the NUL and rejects a
    // longer one outright rather than truncating, so truncate here.
    let mut bytes: Vec<u8> = name.bytes().take(15).collect();
    bytes.push(0);
    // A failure is ignored in both arms — a thread without a name is a
    // debugging inconvenience, never a correctness question.
    // SAFETY: `bytes` is NUL-terminated and outlives the call, and
    // `pthread_self` names the live calling thread.
    #[cfg(target_os = "linux")]
    unsafe {
        libc::pthread_setname_np(libc::pthread_self(), bytes.as_ptr().cast())
    };
    // macOS names the *calling* thread and takes no id, which is why
    // this runs from inside the body rather than from the spawner.
    // SAFETY: `bytes` is NUL-terminated and outlives the call; the name is
    // copied into the calling thread's own record.
    #[cfg(target_os = "macos")]
    unsafe {
        libc::pthread_setname_np(bytes.as_ptr().cast())
    };
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    let _ = bytes;
}
