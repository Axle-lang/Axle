//! Park a thread on a word, and wake what is parked on one — the single
//! primitive [`super`]'s three locks are built from.
//!
//! Entry: `word` is a live `AtomicU32` the caller re-reads after every
//! return. Exit: nothing is guaranteed except that the caller must re-check —
//! a return here is a hint, never an answer, and a wake may be spurious.
//!
//! This is where the seam's only `cfg` lives. On Linux the two functions are
//! `futex(2)`; on any other unix they are a bounded nap over the same word,
//! which is correct precisely because of the re-check contract above. Keeping
//! the split on these two functions is what lets the locks above them be
//! written once.

#[cfg(not(target_os = "linux"))]
use super::Ordering;
use super::{AtomicU32, Duration};
#[cfg(not(target_os = "linux"))]
use crate::os_time::Monotonic;

/// `FUTEX_WAIT` — park while the word still reads the expected value. A
/// `linux/futex.h` opcode, not a tunable.
#[cfg(target_os = "linux")]
const OP_WAIT: libc::c_int = 0;
/// `FUTEX_WAKE` — release up to `count` parked threads.
#[cfg(target_os = "linux")]
const OP_WAKE: libc::c_int = 1;
/// `FUTEX_PRIVATE_FLAG` — the word is never shared between processes, so
/// the kernel may key the wait queue on the address alone.
#[cfg(target_os = "linux")]
const PRIVATE: libc::c_int = 128;

/// How long a wait naps on a unix without `futex`. Short enough that a
/// missed wake costs bounded latency, long enough not to be a spin.
#[cfg(not(target_os = "linux"))]
const FALLBACK_NAP: Duration = Duration::from_micros(200);

/// Park until the word stops reading `expected`, someone wakes it, or
/// `timeout` elapses. Returns on a spurious wake too — every caller
/// re-checks.
#[cfg(target_os = "linux")]
pub fn wait(word: &AtomicU32, expected: u32, timeout: Option<Duration>) {
    let spec = timeout.map(|d| libc::timespec {
        tv_sec: d.as_secs().min(libc::time_t::MAX as u64) as libc::time_t,
        tv_nsec: libc::c_long::from(d.subsec_nanos() as i32),
    });
    let spec_ptr = spec
        .as_ref()
        .map_or(std::ptr::null(), |s| s as *const libc::timespec);
    // SAFETY: `word` is a live `AtomicU32` for the call's duration and
    // `spec_ptr` is either null or borrowed from `spec`, which outlives
    // the call. The kernel only reads the word; every refusal (EAGAIN
    // because the word already moved, EINTR, ETIMEDOUT) is answered by
    // the caller's own re-check.
    unsafe {
        libc::syscall(
            libc::SYS_futex,
            std::ptr::from_ref(word),
            OP_WAIT | PRIVATE,
            expected,
            spec_ptr,
        );
    }
}

/// Release up to `count` threads parked on `word`.
#[cfg(target_os = "linux")]
pub fn wake(word: &AtomicU32, count: i32) {
    // SAFETY: `word` is a live `AtomicU32` for the call's duration; the
    // kernel only reads its address, and waking nothing is not an error.
    unsafe {
        libc::syscall(
            libc::SYS_futex,
            std::ptr::from_ref(word),
            OP_WAKE | PRIVATE,
            count,
        );
    }
}

/// Nap instead of parking, until the word moves or `timeout` elapses.
///
/// Correct because a waiter re-checks its own condition; the cost is that
/// an idle waiter wakes periodically rather than sleeping.
///
/// **The nap is the polling interval, not the wait.** Returning after one
/// nap would make a bounded wait return in 200 µs whatever it was asked
/// for: `Condvar::wait_for(guard, 30ms)` — whose whole contract is the
/// deadline — would answer immediately, and every caller reading that as
/// "the deadline elapsed" would be wrong about a wait that never happened.
/// So the deadline is honoured here and the nap only decides how often the
/// word is looked at in the meantime.
/// The clock is [`Monotonic`], not `std::time::Instant`: `Instant` is a `std`
/// entry point, and one undefined `std` symbol in this object pulls `std`'s
/// whole codegen unit into every program the compiler produces — the floor
/// `axle_internal_lint`'s `std-in-runtime-leaf` rule exists to hold. `os_time` is the runtime's
/// own seam for exactly this, and a clock that will not answer reads as the
/// far future, which makes an unreadable clock end the wait rather than hang
/// it.
#[cfg(not(target_os = "linux"))]
pub fn wait(word: &AtomicU32, expected: u32, timeout: Option<Duration>) {
    let deadline = timeout.map(|t| Monotonic::now().saturating_add(t));
    loop {
        if word.load(Ordering::Relaxed) != expected {
            return;
        }
        // An unbounded wait naps a full interval; a bounded one naps what
        // is left of it when that is shorter, so the return lands on the
        // deadline rather than past it.
        let nap = match deadline {
            None => FALLBACK_NAP,
            Some(end) => {
                let left = end.saturating_duration_since(Monotonic::now());
                if left.is_zero() {
                    return;
                }
                left.min(FALLBACK_NAP)
            }
        };
        let spec = libc::timespec {
            tv_sec: 0,
            tv_nsec: libc::c_long::from(nap.subsec_nanos() as i32),
        };
        // SAFETY: `spec` is a live, fully initialised `timespec` for the
        // call's duration, and the remainder pointer is null, which the
        // call documents as "discard the unslept time".
        unsafe { libc::nanosleep(&spec, std::ptr::null_mut()) };
    }
}

/// Nothing is parked in the fallback, so there is nothing to release — a
/// napping waiter finds the new value on its next look.
#[cfg(not(target_os = "linux"))]
pub fn wake(_word: &AtomicU32, _count: i32) {}
