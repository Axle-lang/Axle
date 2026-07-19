//! The event loop's engine room — IO advancement and the `poll(2)`
//! park. Split from [`crate::coro`] (which owns the `extern "C"` surface
//! and the consume protocol) purely along the "API vs scheduling
//! internals" seam. The coroutine resume round itself lives in the
//! sibling [`crate::coro_round`]; it drives this module's
//! [`advance_io_round`] and settle helpers.

use std::cell::RefCell;
use std::collections::HashMap;
use std::time::{Duration, Instant};

use crate::coro::offload;
use crate::coro::{PollInterest, StashedException, THREAD_POLL_TICK};
use crate::thread::{next_handle, tasks, TaskEntry};

thread_local! {
    /// Per-fd readiness from this thread's most recent `poll(2)`/`WSAPoll`,
    /// consumed (taken) by its very next [`advance_io_round`] then gone.
    /// Thread-local, not global: each OS thread polls and advances in its
    /// own sequential order, so one thread's poll cannot clobber another's.
    /// `None` (never polled, or the no-fd sleep path) = "no fresh data" →
    /// attempt every pending IO, the always-correct fallback. See
    /// [`is_known_not_ready`] for the exact skip rule.
    static LAST_POLL_READY: RefCell<Option<HashMap<i64, bool>>> = const { RefCell::new(None) };
}

/// One attempt pass over every pending IO future. Each entry is
/// taken out of the table for its (non-blocking) attempt — the loop
/// is the only driver, so nothing else can observe the gap — and
/// reinserted when still pending. Completion (or a raise through
/// the exception slot) becomes a `Done` entry.
///
/// A handle the last poll on this thread positively excluded (see
/// [`is_known_not_ready`]) skips its `try_complete` this round — the fd
/// wasn't ready, so the syscall would only return `WouldBlock` again.
pub(crate) fn advance_io_round() -> bool {
    // Acquire #1: drain pending IO futures in one shot.
    let pending = tasks().lock().drain_io();
    if pending.is_empty() {
        return false;
    }
    // Single-use: consumed here and gone, so a later round with no fresh
    // poll behind it falls back to attempting everything again.
    let ready = LAST_POLL_READY.with(|c| c.borrow_mut().take());
    // Attempt each IO lock-free (the syscalls must not be serialised
    // behind the task-table lock), then reinsert all outcomes under a
    // single second acquisition — 2 lock round-trips total.
    // Settle in-place: reuse `pending`'s allocation as the outcome buffer
    // by mapping each (id, io) → (id, entry) without an extra collect().
    let mut progressed = false;
    let outcomes: Vec<(i64, TaskEntry)> = pending
        .into_iter()
        .map(|(id, io)| {
            let entry = if is_known_not_ready(&ready, id) {
                TaskEntry::Io(io)
            } else {
                let e = settle_io(io);
                if matches!(e, TaskEntry::Done { .. }) {
                    progressed = true;
                }
                e
            };
            (id, entry)
        })
        .collect();
    // Acquire #2: reinsert all at once.
    let mut table = tasks().lock();
    for (id, entry) in outcomes {
        table.insert_settled(id, entry);
    }
    progressed
}

/// The skip decision `advance_io_round` applies to each pending IO: `true`
/// only when `ready` came from an actual poll (`Some`) *and* that poll's map
/// explicitly recorded `id` as not ready. No fresh poll (`None`) or `id`
/// absent from the map (registered after the poll started) both mean
/// "unknown status" → attempt. A pure predicate, testable without the table.
fn is_known_not_ready(ready: &Option<HashMap<i64, bool>>, id: i64) -> bool {
    matches!(ready, Some(map) if map.get(&id) == Some(&false))
}

/// Run one non-blocking attempt on `io` and turn the outcome into a task
/// entry: a completed op (or one that raised through the exception slot)
/// becomes `Done`, a `WouldBlock` stays `Io(io)` for a later round. The
/// single source of the attempt→entry transition — shared by the loop's
/// [`advance_io_round`] and the eager [`crate::coro::register_io_eager`]
/// fast path, so the two can never diverge.
///
/// Must run with NO task-table lock held (the syscall inside
/// `try_complete` must not be serialised behind it).
pub(crate) fn settle_io(mut io: Box<dyn crate::coro::IoPollable>) -> TaskEntry {
    // `try_complete` runs stdlib-native poll code across the `extern "C"` await
    // boundary; it is expected to `raise`, never unwind. Catch a stray panic
    // and funnel it into a settled exception rather than let it cross the
    // boundary (UB), mirroring `settle_io`'s ordinary raise capture.
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| io.try_complete())) {
        Ok(Some(result)) => capture_done(result),
        Ok(None) => TaskEntry::Io(io),
        Err(_) => {
            crate::marshal::raise(
                axle_common::lang::exception_name::ILLEGAL_STATE,
                "async IO completion panicked",
            );
            capture_done(0)
        }
    }
}

/// Drain a pending raise from this thread's exception slot into an owned
/// [`StashedException`], or `None` when nothing is pending. A native throw
/// (whose pointer aliases the per-thread placeholder) is snapshotted here —
/// at the only safe moment, before the next throw on this thread overwrites
/// the cell; a user heap exception keeps its independently-owned pointer.
///
/// Shared with [`crate::thread::axle_thread_spawn`]: a spawned worker captures
/// its pending raise the same way the event loop does for a finished coroutine.
pub(crate) fn capture_pending() -> Option<StashedException> {
    // SAFETY: inspects then takes this thread's exception slot; the snapshot
    // reads the placeholder before the slot is cleared. `take_exception_full`
    // reads the class id and pointer and clears in one TLS round-trip (vs. the
    // former class-id-read + take pair), so the snapshot must precede it.
    unsafe {
        if !crate::exception::axle_has_exception() {
            return None;
        }
        let native_message = crate::exception::snapshot_if_native();
        let slot = crate::exception::take_exception_full();
        Some(StashedException {
            ptr: slot.ptr,
            class_id: slot.class_id,
            native_message,
        })
    }
}

/// Wrap an already-computed result into a `Done` entry, draining any raise
/// the producing op left in this thread's exception slot into
/// `Done.exception`. The single point where a result + a pending exception
/// become a settled task entry — shared by [`settle_io`] (the poll path)
/// and [`settle_value`] (the no-poll, already-complete path).
fn capture_done(result: i64) -> TaskEntry {
    TaskEntry::Done {
        result,
        exception: capture_pending(),
        // IO / offload future results carry no `ResultDrop` here (the
        // classification rides `axle_coro_create`, the coroutine path);
        // their cancel-time release is a separate, still-open follow-up.
        result_drop: crate::coro::types::ResultDrop::None,
    }
}

/// Settle a future that completed without an `IoPollable` to poll — the
/// caller already did the work inline and holds the result. Captures a
/// pending raise exactly as [`settle_io`] does, so a synchronously-resolved
/// op carries its exception identically to a reactor-resolved one.
pub(crate) fn settle_value(result: i64) -> TaskEntry {
    capture_done(result)
}

/// Register a future that is **already complete** — the caller resolved it
/// inline (e.g. a write the kernel accepted in full) with no `IoPollable`
/// left to poll. A pending raise is captured into the entry, as in
/// [`crate::coro::register_io_eager`]. Re-exported from `coro` so the
/// stdlib reaches it on the `coro::` path with the other `register_*`.
pub fn register_ready(result: i64) -> i64 {
    let id = next_handle();
    let entry = settle_value(result);
    tasks().lock().insert_settled(id, entry);
    id
}

/// Park when a full round made no progress: `poll(2)` every pending
/// IO fd with a timeout at the nearest timer deadline — the reactor
/// proper. Falls back to a short polling tick when only OS-thread joins are
/// pending (they have no fd to subscribe to); a pending blocking offload
/// instead blocks on its worker pool's completion notify (see
/// [`park_with_cap`], `crate::coro::offload`).
pub(crate) fn park_idle() {
    park_with_cap(None);
}

/// [`park_idle`] capped by an external deadline (`wait_for`).
pub(crate) fn park_idle_until(cap: Instant) {
    park_with_cap(Some(cap));
}

/// Hard ceiling on a single park, even when the nearest timer is far off.
/// Caps the worst-case latency before the loop re-checks IO readiness for
/// work registered after this park began (a fresh IO future joins no
/// running `poll(2)`), trading a periodic wakeup for bounded responsiveness.
const MAX_PARK: Duration = Duration::from_millis(50);

fn park_with_cap(cap: Option<Instant>) {
    let now = Instant::now();
    // A pending offload's worker publishes into its slot and then notifies
    // `offload::wait_for_completion`'s condvar (see `crate::coro::offload`),
    // so when one is outstanding the no-timer fallback can stretch to
    // `MAX_PARK` instead of the short `THREAD_POLL_TICK`: the wait wakes on
    // the real completion well before the cap in the common case. An OS-
    // thread join (`Task<T>`) has no such notify, so it keeps the short
    // polling tick unchanged.
    let has_offload = offload::has_pending();
    let idle_tick = if has_offload {
        MAX_PARK
    } else {
        THREAD_POLL_TICK
    };
    let mut until = match nearest_timer_deadline() {
        Some(d) => d,
        None => now + idle_tick,
    };
    if let Some(cap) = cap {
        until = until.min(cap);
    }
    if until <= now {
        return;
    }
    let timeout = (until - now).min(MAX_PARK);
    let interests = pending_io_interests();
    if interests.is_empty() {
        if has_offload {
            offload::wait_for_completion(timeout);
        } else {
            std::thread::sleep(timeout);
        }
        return;
    }
    let ready = poll_fds(&interests, timeout);
    LAST_POLL_READY.with(|c| *c.borrow_mut() = Some(ready));
}

/// The pending IO futures paired with their poll interest, so a readiness
/// result can be correlated back to the handle it belongs to (see
/// [`poll_fds`]).
fn pending_io_interests() -> Vec<(i64, PollInterest)> {
    let mut interests = Vec::new();
    tasks().lock().for_each_io(|id, e| {
        if let TaskEntry::Io(io) = e {
            interests.push((id, io.interest()));
        }
    });
    interests
}

/// Block on `poll(2)` over the pending IO fds (unix), then correlate each
/// fd's `revents` back to its handle. `true` = ready in its requested
/// direction *or* in an error/hangup state — an exceptional fd is still
/// handed to `try_complete`, whose syscall is the authoritative error
/// source, not parked another round.
#[cfg(unix)]
fn poll_fds(interests: &[(i64, PollInterest)], timeout: Duration) -> HashMap<i64, bool> {
    let mut fds: Vec<libc::pollfd> = interests
        .iter()
        .map(|(_, i)| libc::pollfd {
            fd: i.socket,
            events: if i.write { libc::POLLOUT } else { libc::POLLIN },
            revents: 0,
        })
        .collect();
    let ms = timeout.as_millis().min(i32::MAX as u128) as i32;
    // SAFETY: `fds` is a live, correctly-sized pollfd array; poll
    // only writes `revents` within it.
    unsafe {
        libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, ms.max(1));
    }
    interests
        .iter()
        .zip(fds.iter())
        .map(|((id, interest), pfd)| {
            let want = if interest.write {
                libc::POLLOUT
            } else {
                libc::POLLIN
            };
            let exceptional = libc::POLLERR | libc::POLLHUP | libc::POLLNVAL;
            (*id, pfd.revents & (want | exceptional) != 0)
        })
        .collect()
}

/// Windows: `WSAPoll` — identical semantics to POSIX `poll(2)`,
/// available since Vista. Replaces the previous `sleep(timeout)`
/// fallback which cost ~200 µs per pending IO on loopback connections
/// (one sleep per accept/read/write that returns WouldBlock). Correlates
/// each socket's `revents` back to its handle exactly like the unix path.
///
/// `WSAPoll` in `Ws2_32.dll` (already linked by the stdlib net layer).
#[cfg(windows)]
fn poll_fds(interests: &[(i64, PollInterest)], timeout: Duration) -> HashMap<i64, bool> {
    if interests.is_empty() {
        std::thread::sleep(timeout);
        return HashMap::new();
    }
    // WSAPOLLFD layout (WinSDK Winsock2.h):
    //   SOCKET fd  — UINT_PTR (pointer-sized: 8 bytes on x64)
    //   SHORT  events
    //   SHORT  revents
    // `#[repr(C)]` aligns to the 8-byte `fd`, so the struct is 16 bytes
    // (8 + 2 + 2, padded to the 8-byte alignment) — matching the WinSDK
    // `WSAPOLLFD` stride. The asserts below freeze that so a future field
    // change fails to compile instead of passing a malformed array to
    // `WSAPoll`.
    #[repr(C)]
    struct WsaPollFd {
        fd: usize,    // SOCKET = UINT_PTR
        events: i16,  // SHORT
        revents: i16, // SHORT
    }
    const _: () = assert!(std::mem::size_of::<WsaPollFd>() == 16);
    const _: () = assert!(std::mem::align_of::<WsaPollFd>() == 8);
    // WinSDK: POLLRDNORM = 0x0100, POLLWRNORM = 0x0010, POLLERR = 0x0001,
    // POLLHUP = 0x0002, POLLNVAL = 0x0004 (same bit values as POSIX poll).
    const POLLRDNORM: i16 = 0x0100_u16 as i16;
    const POLLWRNORM: i16 = 0x0010_u16 as i16;
    const POLLERR: i16 = 0x0001;
    const POLLHUP: i16 = 0x0002;
    const POLLNVAL: i16 = 0x0004;
    // Lower-case `ws2_32` to match the import library's on-disk name. The
    // Windows SDK ships `ws2_32.lib`; native MSVC link resolves it
    // case-insensitively, but the cross-compile (`cargo-xwin`, lld-link on a
    // case-sensitive Linux filesystem) cannot open a bare `Ws2_32.lib`, which
    // failed the release link.
    #[link(name = "ws2_32")]
    extern "system" {
        fn WSAPoll(fds: *mut WsaPollFd, n: u32, timeout_ms: i32) -> i32;
    }
    let mut fds: Vec<WsaPollFd> = interests
        .iter()
        .map(|(_, i)| WsaPollFd {
            fd: i.socket as usize,
            events: if i.write { POLLWRNORM } else { POLLRDNORM },
            revents: 0,
        })
        .collect();
    let ms = timeout.as_millis().min(i32::MAX as u128) as i32;
    // SAFETY: `fds` is a live, correctly-sized array; WSAPoll only
    // writes `revents` within it.
    unsafe { WSAPoll(fds.as_mut_ptr(), fds.len() as u32, ms.max(1)) };
    interests
        .iter()
        .zip(fds.iter())
        .map(|((id, interest), pfd)| {
            let want = if interest.write {
                POLLWRNORM
            } else {
                POLLRDNORM
            };
            let exceptional = POLLERR | POLLHUP | POLLNVAL;
            (*id, pfd.revents & (want | exceptional) != 0)
        })
        .collect()
}

/// Non-unix, non-windows fallback: sleep and let the next round's
/// non-blocking attempts pick up readiness. No per-fd correlation here, so
/// the empty map reads as "no fresh data" → attempt every pending IO.
#[cfg(all(not(unix), not(windows)))]
fn poll_fds(_interests: &[(i64, PollInterest)], timeout: Duration) -> HashMap<i64, bool> {
    std::thread::sleep(timeout.min(Duration::from_millis(5)));
    HashMap::new()
}

fn nearest_timer_deadline() -> Option<Instant> {
    tasks().lock().nearest_timer()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The readiness-correlation skip/attempt decision, tested as a pure
    /// predicate (not by driving `advance_io_round` against the shared,
    /// cross-test task table, which other concurrently-running tests also
    /// drive and would make a call-count assertion flaky).
    #[test]
    fn is_known_not_ready_skips_only_an_explicit_exclusion() {
        // No fresh poll data at all — always attempt.
        assert!(!is_known_not_ready(&None, 42));

        // A poll ran but never covered this handle (e.g. registered after
        // the poll started) — always attempt.
        assert!(!is_known_not_ready(&Some(HashMap::new()), 42));

        // The poll covered it and found it ready — attempt.
        let mut ready = HashMap::new();
        ready.insert(42, true);
        assert!(!is_known_not_ready(&Some(ready.clone()), 42));

        // The poll covered it and positively excluded it — skip.
        ready.insert(42, false);
        assert!(is_known_not_ready(&Some(ready), 42));
    }
}
