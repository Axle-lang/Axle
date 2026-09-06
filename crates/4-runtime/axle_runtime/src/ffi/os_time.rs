//! Wall clock, monotonic clock and thread sleep, from the operating system.
//!
//! `std::time::SystemTime`, `std::time::Instant` and `std::thread::sleep`
//! answer the same three questions, and all are `std` entry points that reach
//! `panic!` inside their own bodies. What that costs is not the panic — it is
//! the **link edge**: the object holding the runtime's `extern "C"` entry
//! points names them as undefined symbols, so the linker pulls `std`'s codegen
//! unit into every program, and with it the panic hook, the backtrace printer
//! and the symbol demangler. A program whose `main` is `return 0` pays for a
//! clock it never reads.
//!
//! [`Duration`] stays: it is `core`'s, pure arithmetic over two integers, and
//! names no symbol the linker has to go and find.
//!
//! The measurement is in `.claude/roadmap/perf.md` §6.9, and the mechanism is
//! why this module exists rather than a `#[cold]` wrapper: an edge is followed
//! at link time whether or not the call is ever reached at run time.
//!
//! **The platform lives in the `sys` blocks at the bottom** and nowhere else —
//! the shape [`crate::os_thread`] and `io_poller`'s raw-handle trio already
//! follow, so `check_platform_cross.sh` can hold the line. A target that is
//! neither Windows nor unix says so at compile time rather than losing its
//! clock silently.
//!
//! Entry: nothing — every query is callable at any point, from any thread.
//! Exit: all three are **total**, and each names the direction its failure
//! runs. The wall clock the OS refuses answers `0`, the epoch, because its
//! caller reports a timestamp nobody can act on. The monotonic clock the OS
//! refuses answers [`Monotonic::UNREADABLE`], the *far future*, because its
//! callers compare it against deadlines: an unreadable clock that answered
//! zero would put every deadline forever ahead and hang the event loop, while
//! one that answers the maximum puts every deadline already behind — the loop
//! spins where it would have slept, which is wasteful and still answers. A
//! negative sleep is a no-op.

use core::time::Duration;

const NANOS_PER_SEC: u64 = 1_000_000_000;
const NANOS_PER_MILLI: u64 = 1_000_000;

/// A `Duration` as a nanosecond count, clamped rather than widened.
///
/// `Duration` counts seconds in a `u64` and so spans further than a `u64` of
/// nanoseconds can; the clamp is what keeps that gap from wrapping into a
/// small number, which every caller here would read as "already elapsed".
fn duration_nanos(d: Duration) -> u64 {
    d.as_secs()
        .saturating_mul(NANOS_PER_SEC)
        .saturating_add(u64::from(d.subsec_nanos()))
}

/// One reading of the platform's **monotonic** clock, in nanoseconds from an
/// origin the platform picks and never restates (boot, on both of them).
///
/// Only differences between two readings mean anything, which is exactly what
/// the event loop asks of it: order two deadlines, park until the nearest,
/// decide whether one has passed. The origin being unspecified is also what
/// makes it the right clock for that job — the wall clock jumps when the
/// machine is re-synchronised, and a deadline that moved backwards with it
/// would fire late by however far the correction went.
///
/// `Copy` and eight bytes wide: it is a `BTreeMap` key in
/// [`crate::task_table`] and travels by value through every scheduling path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Monotonic(u64);

impl Monotonic {
    /// What [`Monotonic::now`] answers when the platform refuses its clock.
    ///
    /// The maximum rather than zero, and the module header says why: this
    /// value is compared against deadlines, and the two directions are a
    /// spinning loop versus a hung one.
    pub(crate) const UNREADABLE: Monotonic = Monotonic(u64::MAX);

    /// Read the clock now, or [`Monotonic::UNREADABLE`] when the platform
    /// will not answer.
    pub(crate) fn now() -> Monotonic {
        sys::monotonic_nanos().map_or(Monotonic::UNREADABLE, Monotonic)
    }

    /// This reading advanced by `millis`, clamped at the representable end.
    ///
    /// Saturating rather than wrapping because `millis` is user-controlled
    /// (`Timer.after(hugeValue)`, `wait_for`): a wrap would land the deadline
    /// in the *past* and resolve a timer the program asked to be far away,
    /// and a panic would unwind across the `extern "C"` boundary (CONV-023).
    /// Clamped, the far-future deadline is simply never reached.
    pub(crate) fn saturating_add_millis(self, millis: u64) -> Monotonic {
        self.saturating_add_nanos(millis.saturating_mul(NANOS_PER_MILLI))
    }

    /// This reading advanced by `by`, clamped the same way.
    pub(crate) fn saturating_add(self, by: Duration) -> Monotonic {
        self.saturating_add_nanos(duration_nanos(by))
    }

    fn saturating_add_nanos(self, nanos: u64) -> Monotonic {
        Monotonic(self.0.saturating_add(nanos))
    }

    /// How long after `earlier` this reading is; zero when it is not after it.
    ///
    /// The clamp at zero is the answer to a caller that ordered the two
    /// wrongly, and to the one case the platform can produce it legitimately:
    /// two readings taken close enough together to land on the same tick.
    /// A wrapped subtraction would report five hundred years and park the
    /// event loop for the life of the process.
    pub(crate) fn saturating_duration_since(self, earlier: Monotonic) -> Duration {
        Duration::from_nanos(self.0.saturating_sub(earlier.0))
    }
}

/// Milliseconds since the Unix epoch, or `0` when the platform's clock
/// refuses to answer.
///
/// Total by design. The callers are `__axle_now` and the stdlib's
/// `std::sys::now`, both `extern "C"` entry points with an `i64` return and
/// no error channel — a failure here would have to become a panic crossing
/// the C-ABI boundary (UB, CONV-023), so the clock that cannot be read
/// reports the epoch instead.
pub fn wall_clock_millis() -> i64 {
    sys::wall_clock_millis()
}

/// The monotonic clock in nanoseconds, clamped into the `i64` the Axle ABI
/// returns — the reading behind the stdlib's `std::sys::nanoTime`.
///
/// Anchored where the platform anchors it (boot), not at process start: an
/// origin the process picks would have to be recorded somewhere, and the
/// value is documented as meaningful only in differences. Only the clamp is
/// this function's own decision, and it inherits [`Monotonic::UNREADABLE`]'s
/// direction — a refused clock reads as the far future, so a difference taken
/// against it is large rather than negative.
pub fn monotonic_nanos() -> i64 {
    let Monotonic(nanos) = Monotonic::now();
    nanos.min(i64::MAX as u64) as i64
}

/// One `FILETIME` conversion for the crate: the wall clock and every file
/// timestamp are the same 100-nanosecond count from the same 1601 origin, and
/// a second copy of the epoch offset is a second place for it to be wrong.
/// Re-exported rather than reimplemented — the conversion itself stays in the
/// seam with the clock it converts.
#[cfg(windows)]
pub(crate) use sys::filetime_unix_millis;

/// A POSIX `timespec` as milliseconds since the Unix epoch.
///
/// Module scope rather than inside the unix seam, so a host that cannot run
/// `clock_gettime` can still hold this: the seam is the syscall, and every
/// decision that got the answer wrong is here.
///
/// A negative field is a clock that has not been set — a dead RTC, a container
/// started before its host's time reached it. It answers the epoch, which is
/// what a refused call answers and what the Windows half already answers for a
/// pre-1970 `FILETIME`: [`wall_clock_millis`] promises **one** behaviour, and a
/// platform that returned a negative timestamp instead would make that doc
/// false on one of the two. The arithmetic saturates, because a garbage
/// `tv_sec` overflowing a plain multiply is a panic in a debug build — across
/// the `extern "C"` boundary this is reached through.
#[cfg(any(unix, test))]
fn timespec_unix_millis(secs: i64, nanos: i64) -> i64 {
    /// Milliseconds in a second.
    const MILLIS_PER_SEC: i64 = 1_000;

    if secs < 0 || nanos < 0 {
        return 0;
    }
    secs.saturating_mul(MILLIS_PER_SEC)
        .saturating_add(nanos / (NANOS_PER_MILLI as i64))
}

/// Block the calling thread for `millis` milliseconds.
///
/// A negative duration is a no-op, not a hang: the sign bit widened into an
/// unsigned count is a wait of roughly five hundred million years, and the
/// clamp is what keeps a caller's arithmetic slip from looking like a
/// deadlock.
pub fn sleep_millis(millis: i64) {
    if millis <= 0 {
        return;
    }
    sys::sleep_millis(millis as u64);
}

/// Block the calling thread for at least `at_least`.
///
/// The underlying sleep is millisecond-granular on both platforms, so a
/// sub-millisecond request is rounded **up** to one millisecond rather than
/// down to zero: down, a caller asking for a short pause between polls would
/// get no pause at all, and the park it wrote would be a busy loop.
pub(crate) fn sleep_at_least(at_least: Duration) {
    let nanos = duration_nanos(at_least);
    if nanos == 0 {
        return;
    }
    let millis = nanos.div_ceil(NANOS_PER_MILLI);
    sleep_millis(millis.min(i64::MAX as u64) as i64);
}

#[cfg(windows)]
mod sys {
    use std::sync::atomic::{AtomicU64, Ordering};

    /// Intervals of 100 ns between 1601-01-01 (the FILETIME epoch) and
    /// 1970-01-01 (the Unix one). A layout constant of the platform's clock,
    /// not a measurement.
    const FILETIME_TO_UNIX_100NS: u64 = 116_444_736_000_000_000;
    /// 100-ns intervals per millisecond.
    const HUNDRED_NS_PER_MILLI: u64 = 10_000;

    #[repr(C)]
    struct Filetime {
        low: u32,
        high: u32,
    }

    // Declared here rather than taken from `windows-sys`: the runtime's
    // platform surface is four calls wide, and a dependency whose own crate
    // graph the linker must then walk is a poor trade for four declarations.
    extern "system" {
        fn GetSystemTimeAsFileTime(out: *mut Filetime);
        fn Sleep(millis: u32);
        fn QueryPerformanceCounter(out: *mut i64) -> i32;
        fn QueryPerformanceFrequency(out: *mut i64) -> i32;
    }

    /// The performance counter's tick rate, cached after the first read.
    ///
    /// Fixed for the life of the system, so one read answers for the process.
    /// `0` is the "not read yet" state *and* the "the platform would not say"
    /// state: both mean "ask again", and asking again is a single call on a
    /// path that already parks.
    static TICKS_PER_SEC: AtomicU64 = AtomicU64::new(0);

    fn ticks_per_sec() -> u64 {
        let cached = TICKS_PER_SEC.load(Ordering::Relaxed);
        if cached != 0 {
            return cached;
        }
        let mut freq: i64 = 0;
        // SAFETY: `freq` is a live `i64`, the only thing the call writes.
        let ok = unsafe { QueryPerformanceFrequency(&mut freq) };
        // A non-positive rate is not a rate. Report zero and let the caller
        // fall back rather than divide by it.
        if ok == 0 || freq <= 0 {
            return 0;
        }
        let freq = freq as u64;
        TICKS_PER_SEC.store(freq, Ordering::Relaxed);
        freq
    }

    pub(super) fn monotonic_nanos() -> Option<u64> {
        let freq = ticks_per_sec();
        if freq == 0 {
            return None;
        }
        let mut ticks: i64 = 0;
        // SAFETY: `ticks` is a live `i64`, the only thing the call writes.
        let ok = unsafe { QueryPerformanceCounter(&mut ticks) };
        if ok == 0 || ticks < 0 {
            return None;
        }
        let ticks = ticks as u64;
        // Whole seconds first, then the remainder — rather than
        // `ticks * NANOS_PER_SEC / freq`, whose numerator overflows `u64` at a
        // tick count the counter reaches within an ordinary uptime. The
        // remainder is what carries the sub-millisecond resolution the event
        // loop's short parks are measured in, so it is scaled, not dropped.
        let secs = ticks / freq;
        let rem = ticks % freq;
        let sub = rem
            .checked_mul(super::NANOS_PER_SEC)
            .map_or(0, |scaled| scaled / freq);
        Some(
            secs.saturating_mul(super::NANOS_PER_SEC)
                .saturating_add(sub),
        )
    }

    pub(super) fn wall_clock_millis() -> i64 {
        let mut ft = Filetime { low: 0, high: 0 };
        // SAFETY: `ft` is a live, correctly-shaped FILETIME the call only
        // writes; the function has no failure mode and returns nothing.
        unsafe { GetSystemTimeAsFileTime(&mut ft) };
        filetime_unix_millis((u64::from(ft.high) << 32) | u64::from(ft.low))
    }

    /// A `FILETIME` tick count as milliseconds since the Unix epoch. A
    /// reading before 1970 is not a time this ABI can express and the
    /// subtraction would wrap, so it answers the epoch — the answer
    /// [`super::wall_clock_millis`] documents for an unreadable clock.
    pub(crate) fn filetime_unix_millis(ticks: u64) -> i64 {
        match ticks.checked_sub(FILETIME_TO_UNIX_100NS) {
            Some(since_epoch) => (since_epoch / HUNDRED_NS_PER_MILLI) as i64,
            None => 0,
        }
    }

    pub(super) fn sleep_millis(millis: u64) {
        // `Sleep` takes a `u32`; a longer wait is served by repeating it
        // rather than by truncating, which would return early.
        let mut left = millis;
        while left > 0 {
            let slice = left.min(u64::from(u32::MAX - 1));
            // SAFETY: a scalar-argument call with no failure mode.
            unsafe { Sleep(slice as u32) };
            left -= slice;
        }
    }
}

#[cfg(unix)]
mod sys {
    use super::{timespec_unix_millis, NANOS_PER_MILLI, NANOS_PER_SEC};

    pub(super) fn wall_clock_millis() -> i64 {
        let mut ts = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: `ts` is a live, correctly-shaped `timespec` the call only
        // writes.
        let rc = unsafe { libc::clock_gettime(libc::CLOCK_REALTIME, &mut ts) };
        if rc != 0 {
            return 0;
        }
        // `time_t` and the nanosecond field are `i64` on the 64-bit targets
        // this builds for and narrower on others, so the widening is written
        // as a cast: `i64::from` does not compile where they are already
        // `i64`, and the lint that flags the cast there is target-specific in
        // the same way.
        #[allow(clippy::unnecessary_cast)]
        timespec_unix_millis(ts.tv_sec as i64, ts.tv_nsec as i64)
    }

    pub(super) fn monotonic_nanos() -> Option<u64> {
        let mut ts = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: `ts` is a live, correctly-shaped `timespec` the call only
        // writes.
        let rc = unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
        // A refused or nonsensical reading is reported as unreadable, which
        // the caller turns into "every deadline has passed" — see the module
        // header for which failure that direction protects against.
        if rc != 0 || ts.tv_sec < 0 || ts.tv_nsec < 0 {
            return None;
        }
        Some(
            (ts.tv_sec as u64)
                .saturating_mul(NANOS_PER_SEC)
                .saturating_add(ts.tv_nsec as u64),
        )
    }

    pub(super) fn sleep_millis(millis: u64) {
        let total_nanos = (millis as i64).saturating_mul(NANOS_PER_MILLI as i64);
        let mut req = libc::timespec {
            tv_sec: (total_nanos / (NANOS_PER_SEC as i64)) as libc::time_t,
            tv_nsec: (total_nanos % (NANOS_PER_SEC as i64)) as _,
        };
        let mut rem = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // A signal cuts the wait short and reports what is left in `rem`.
        // Resuming with the remainder is what makes this a sleep of the
        // requested length rather than of "however long until the first
        // signal" — the guarantee the caller reads from the name.
        //
        // The loop condition is the **remainder**, not `errno`: `EINTR` is the
        // only failure that leaves one, and the spelling of the errno slot is
        // per-platform (`__errno_location` on glibc, `__error` elsewhere) —
        // a seam this module would have to widen for a fact it can read off
        // the argument it already passed. Any other failure leaves `rem` as
        // this call left it, which is zero, and ends the loop.
        loop {
            // SAFETY: both structs are live for the call, which writes only
            // `rem`.
            let rc = unsafe { libc::nanosleep(&req, &mut rem) };
            if rc == 0 || (rem.tv_sec == 0 && rem.tv_nsec == 0) {
                return;
            }
            req = rem;
            rem = libc::timespec {
                tv_sec: 0,
                tv_nsec: 0,
            };
        }
    }
}

#[cfg(not(any(windows, unix)))]
compile_error!(
    "axle_runtime::os_time has no clock or sleep for this target — widen the \
     `sys` blocks in this module, the way `os_thread` names its own seam."
);

#[cfg(test)]
mod tests {
    use super::*;

    /// A clock that has not been set reads negative on unix and answers the
    /// epoch on Windows. One function, one answer: without the guard the two
    /// platforms disagree on the same machine state, and `wall_clock_millis`'s
    /// doc — which promises `0` for a clock that will not answer — is false on
    /// whichever one you are not looking at.
    #[test]
    fn test_timespec_unix_millis_answers_the_epoch_for_an_unset_clock() {
        assert_eq!(timespec_unix_millis(-1, 0), 0);
        assert_eq!(timespec_unix_millis(0, -1), 0);
        assert_eq!(timespec_unix_millis(i64::MIN, i64::MIN), 0);
    }

    /// A nonsense `tv_sec` must not overflow the multiply. An overflow here is
    /// a panic in a debug build, taken across the `extern "C"` boundary this
    /// is reached through.
    #[test]
    fn test_timespec_unix_millis_saturates_instead_of_overflowing() {
        assert_eq!(timespec_unix_millis(i64::MAX, 999_999_999), i64::MAX);
    }

    /// And an ordinary reading is still the sum of its two terms.
    #[test]
    fn test_timespec_unix_millis_converts_an_ordinary_reading() {
        assert_eq!(timespec_unix_millis(2, 500_000_000), 2_500);
        assert_eq!(timespec_unix_millis(0, 999_999), 0);
    }

    /// The clock reads a plausible epoch and does not run backwards.
    ///
    /// The floor is a date already past, so a clock source that silently
    /// answers `0` — or a unit conversion off by a factor of a thousand —
    /// fails here rather than producing a timestamp nobody reads closely.
    #[test]
    fn test_wall_clock_millis_is_plausible_and_nondecreasing() {
        let first = wall_clock_millis();
        assert!(
            first > 1_672_531_200_000,
            "implausible epoch ms: {first} (2023-01-01 is the floor)"
        );
        let second = wall_clock_millis();
        assert!(
            second >= first,
            "the clock must not go backwards: {second} < {first}"
        );
    }

    /// A negative duration is a no-op. Widened into an unsigned count it
    /// would be a wait of roughly five hundred million years, which reads as
    /// a deadlock and not as the arithmetic slip it is.
    #[test]
    fn test_sleep_millis_negative_returns_immediately() {
        let before = wall_clock_millis();
        sleep_millis(-500);
        assert!(
            wall_clock_millis() - before < 200,
            "a negative sleep must not block"
        );
    }

    /// A sub-millisecond wait still waits.
    ///
    /// The platform sleep is millisecond-granular, so a duration below one
    /// millisecond rounded *down* is no wait at all — and the caller is the
    /// event loop's idle park, whose whole purpose is to stop spinning. The
    /// assertion is on the clock rather than on the return, because a park
    /// that returned instantly would pass an "it was called" test.
    #[test]
    fn test_sleep_at_least_rounds_a_sub_millisecond_wait_up() {
        let started = Monotonic::now();
        sleep_at_least(Duration::from_micros(200));
        let waited = Monotonic::now().saturating_duration_since(started);
        assert!(
            waited >= Duration::from_micros(200),
            "a 200 us park returned after {waited:?} — rounded down to nothing"
        );
    }

    /// The monotonic clock never runs backwards — the one property every
    /// deadline comparison in the event loop rests on. A `BTreeMap` keyed on
    /// readings that could go back would order two timers by the wrong one.
    #[test]
    fn test_monotonic_now_never_goes_backwards() {
        let mut previous = Monotonic::now();
        for _ in 0..10_000 {
            let current = Monotonic::now();
            assert!(
                current >= previous,
                "the monotonic clock went backwards: {current:?} < {previous:?}"
            );
            previous = current;
        }
    }

    /// A measured span brackets the sleep that produced it. Catches a unit
    /// conversion off by a factor of a thousand in either direction, which a
    /// pair of readings compared against each other alone would not.
    #[test]
    fn test_monotonic_elapsed_span_brackets_the_sleep_it_measured() {
        let started = Monotonic::now();
        sleep_millis(30);
        let waited = Monotonic::now().saturating_duration_since(started);
        assert!(
            waited >= Duration::from_millis(25),
            "a 30 ms sleep measured {waited:?} — too short to be nanoseconds"
        );
        assert!(
            waited < Duration::from_secs(10),
            "a 30 ms sleep measured {waited:?} — the scale is wrong"
        );
    }

    /// The clock resolves finer than a millisecond.
    ///
    /// The guard is on the Windows tick conversion: a performance counter
    /// scaled by `ticks / freq` alone truncates every sub-second span to
    /// zero, and the remainder term is what carries the rest. A truncating
    /// conversion makes the first observable step exactly one of whatever
    /// unit survived, so the assertion is on the size of that step, not on
    /// its mere existence — a clock that ticked once per millisecond would
    /// pass an "it advances" test unharmed.
    #[test]
    fn test_monotonic_first_observable_step_is_below_one_millisecond() {
        let started = Monotonic::now();
        let mut stepped = None;
        for _ in 0..50_000_000u64 {
            let current = Monotonic::now();
            if current > started {
                stepped = Some(current.saturating_duration_since(started));
                break;
            }
        }
        let step = stepped.unwrap_or_else(|| panic!("the clock never advanced"));
        assert!(
            step < Duration::from_millis(1),
            "the first observable step was {step:?}: the sub-second term is              being truncated away"
        );
    }

    /// A far-out deadline clamps instead of wrapping into the past.
    ///
    /// `ms` reaches this arithmetic straight from user code
    /// (`Timer.after(hugeValue)`), and a wrap would resolve a timer the
    /// program asked to be effectively never — the opposite of what it wrote.
    #[test]
    fn test_monotonic_saturating_add_millis_clamps_instead_of_wrapping() {
        let now = Monotonic::now();
        let far = now.saturating_add_millis(u64::MAX);
        assert!(far >= now, "a huge delay landed in the past: {far:?}");
        assert_eq!(far, Monotonic::UNREADABLE, "the clamp is the maximum");
    }

    /// Two readings ordered the wrong way round answer zero, not five
    /// hundred years — the difference between a park that returns at once
    /// and one that outlives the process.
    #[test]
    fn test_monotonic_duration_since_a_later_reading_is_zero() {
        let earlier = Monotonic::now();
        sleep_millis(2);
        let later = Monotonic::now();
        assert_eq!(
            earlier.saturating_duration_since(later),
            Duration::ZERO,
            "a reversed span must clamp to zero, never wrap"
        );
    }

    /// And a real one actually waits, so the test above cannot pass on a
    /// sleep that does nothing at all.
    #[test]
    fn test_sleep_millis_waits_at_least_the_requested_time() {
        let before = wall_clock_millis();
        sleep_millis(30);
        let waited = wall_clock_millis() - before;
        assert!(waited >= 25, "a 30 ms sleep waited {waited} ms");
    }
}
