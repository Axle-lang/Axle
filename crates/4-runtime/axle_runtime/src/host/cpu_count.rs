//! How many CPU threads this machine can run at once, and how many carriers
//! that buys.
//!
//! Each carrier is one operating system thread running its own task loop, and
//! a pool narrower than the machine leaves cores idle. The figure is asked of
//! the host, like `target-cpu` and the last-level cache, because a constant
//! would compile one development box into every program.
//!
//! # The default, and which way it is conservative
//!
//! `cpus - 1`, floor [`MIN_CARRIER_COUNT`], where `cpus` is what the process may
//! run on — the affinity mask where the platform reports one. One core is left
//! to the kernel and to the threads this runtime spends unnamed (the offload
//! pool, the reactor, the interrupt writer), which would otherwise compete with
//! a carrier for a core. The floor keeps the model on a single-core host: one
//! carrier would make every wake local and every `spawn` a queue.
//!
//! **Conservative against oversubscription; it forfeits the last core.** The
//! figure is a default, [`runtime_env::CARRIERS_ENV`] is the lever, and it wins
//! over the probe.
//!
//! # Why the reads are primed
//!
//! [`runtime_env::CARRIERS_ENV`] is read once per process, by [`prime`], while
//! the calling thread is still the only one — see [`crate::os_env`] for why a
//! read racing a `setenv` is removed rather than guarded. The caches are plain
//! atomics for [`super::llc`]'s reason: a `OnceLock` is a link edge into
//! `std`'s `Once`.

use core::sync::atomic::{AtomicUsize, Ordering};

use axle_common::abi::runtime_env;

use crate::os_env;

/// The smallest pool the default will start, however few cores the host has.
const MIN_CARRIER_COUNT: usize = 2;

/// The largest pool either path starts. Every carrier is an operating system
/// thread with its own stack reservation, so a count past this is a misread
/// variable rather than a request.
const MAX_CARRIER_COUNT: usize = 64;

/// The probed thread count, cached for the life of the process. `0` is "not
/// probed yet" — never an answer, since [`sys::hardware_threads`] floors at
/// one.
static THREADS: AtomicUsize = AtomicUsize::new(0);

/// The override as the environment cache holds it: a count, or [`UNSET`] for
/// "it was asked and named nothing", distinct from a count, which
/// [`parse_override`] never lets below one. Without the cache every thread
/// creation would walk `environ` again.
static OVERRIDE: os_env::Cached = os_env::Cached::new();

/// The environment was read and named no count.
const UNSET: u64 = 0;

/// How many carriers the pool should start.
///
/// Read by [`prime`] and by the registry's boot; the pool is built once per
/// process and never resized.
pub(crate) fn carrier_count() -> usize {
    if let Some(requested) = from_env() {
        return requested;
    }
    default_count(hardware_threads())
}

/// The pool a host of `cores` threads starts when nothing overrides it.
///
/// Apart from [`carrier_count`] so a test does not depend on the environment
/// of the machine running it. Both bounds bind: a host past
/// [`MAX_CARRIER_COUNT`] starts the cap rather than one thread per core.
fn default_count(cores: usize) -> usize {
    cores
        .saturating_sub(1)
        .clamp(MIN_CARRIER_COUNT, MAX_CARRIER_COUNT)
}

/// Force the override read, and the probe with it, while this is still the only
/// thread. Called from [`crate::os_thread::spawn`] beside the other primed
/// readers; only the first call reads.
pub(crate) fn prime() {
    let _ = carrier_count();
}

/// How many threads this machine can run at once, at least one.
pub(crate) fn hardware_threads() -> usize {
    let cached = THREADS.load(Ordering::Relaxed);
    if cached != 0 {
        return cached;
    }
    let count = sys::hardware_threads();
    THREADS.store(count, Ordering::Relaxed);
    count
}

/// The online thread count narrowed to what the process may run on, when the
/// platform reported that: never above the online count, never below one.
///
/// Apart from the `sys` blocks so the narrowing is tested on every platform
/// rather than only where a mask can be set.
#[cfg(any(unix, windows))]
fn narrowed_to_allowed(online: usize, allowed: Option<usize>) -> usize {
    match allowed {
        Some(allowed) => allowed.clamp(1, online.max(1)),
        None => online,
    }
}

/// The number of processors a single processor group's affinity mask allows, or
/// `None` for an empty mask — which a platform answers when it has no mask to report.
#[cfg(any(windows, test))]
fn allowed_from_mask(mask: usize) -> Option<usize> {
    (mask != 0).then(|| mask.count_ones() as usize)
}

/// The [`runtime_env::CARRIERS_ENV`] override, when it is set.
///
/// The environment is asked once and the answer kept: a repeated query would
/// walk `environ` within reach of a concurrent `setenv`.
fn from_env() -> Option<usize> {
    let held = OVERRIDE.decoded(runtime_env::CARRIERS_ENV, |raw| {
        parse_override(raw)
            .and_then(|count| u64::try_from(count).ok())
            .unwrap_or(UNSET)
    });
    if held == UNSET {
        return None;
    }
    usize::try_from(held).ok()
}

/// What the override means, apart from where it is read.
///
/// Apart from [`from_env`] so its cases are tested without `set_var`, which
/// races every other test thread reading the environment.
///
/// An unset, unparsable or zero value is *ignored*, not fatal: refusing to
/// start over a typo in a tuning knob is the worse failure. A value above
/// [`MAX_CARRIER_COUNT`] is clamped rather than refused.
///
/// The [`MIN_CARRIER_COUNT`] floor belongs to the *default*: a caller who names
/// a width — one carrier included — has answered that question.
fn parse_override(raw: Option<&str>) -> Option<usize> {
    let requested = raw?.trim().parse::<usize>().ok().filter(|n| *n > 0)?;
    Some(requested.min(MAX_CARRIER_COUNT))
}

/// The platform half, one arm per supported target. A target none of them
/// names answers one rather than failing to compile: a smaller pool is a
/// latency difference, an absent one a runtime that cannot spawn.
#[cfg(unix)]
mod sys {
    /// Threads the program may actually run on: the host's online threads,
    /// narrowed to the calling thread's affinity mask where the platform
    /// reports one: a taskset or a container cpuset narrows the mask, not the
    /// online count. A cgroup's CPU bandwidth quota is not read (a file read
    /// this crate keeps off `std`), so a quota-limited container sees its
    /// cpuset's width.
    pub(super) fn hardware_threads() -> usize {
        // SAFETY: `sysconf` takes an integer selector and touches no memory.
        let online = unsafe { libc::sysconf(libc::_SC_NPROCESSORS_ONLN) };
        let online = if online <= 0 { 1 } else { online as usize };
        super::narrowed_to_allowed(online, allowed_threads())
    }

    /// The CPUs the calling thread's affinity mask holds, or `None` when the
    /// platform has no such query or it failed or answered an empty mask.
    #[cfg(target_os = "linux")]
    fn allowed_threads() -> Option<usize> {
        // SAFETY: `cpu_set_t` is a plain bit array, valid all-zero.
        let mut set: libc::cpu_set_t = unsafe { core::mem::zeroed() };
        // SAFETY: `set` is live for the call and the size passed is its own, so
        // the kernel writes inside it.
        let rc = unsafe {
            libc::sched_getaffinity(0, core::mem::size_of::<libc::cpu_set_t>(), &mut set)
        };
        if rc != 0 {
            return None;
        }
        // SAFETY: `set` is an initialised `cpu_set_t` the kernel just filled;
        // `CPU_COUNT` reads its own fixed size and nothing past it.
        let count = unsafe { libc::CPU_COUNT(&set) };
        usize::try_from(count).ok().filter(|count| *count > 0)
    }

    /// No affinity query on this unix: the online count stands.
    #[cfg(not(target_os = "linux"))]
    fn allowed_threads() -> Option<usize> {
        None
    }
}

#[cfg(windows)]
mod sys {
    use core::ffi::c_void;

    /// `ALL_PROCESSOR_GROUPS`: every group, not just the one this thread
    /// started in.
    const ALL_PROCESSOR_GROUPS: u32 = 0xFFFF;

    #[link(name = "kernel32")]
    extern "system" {
        /// Threads the host currently has online, across every processor group.
        fn GetActiveProcessorCount(group: u32) -> u32;
        /// How many processor groups the host has.
        fn GetActiveProcessorGroupCount() -> u16;
        /// The pseudo-handle of the calling process, which needs no close.
        fn GetCurrentProcess() -> *mut c_void;
        /// The process's and the system's affinity masks, within the process's
        /// processor group.
        fn GetProcessAffinityMask(
            process: *mut c_void,
            process_mask: *mut usize,
            system_mask: *mut usize,
        ) -> i32;
    }

    /// Threads the program may run on, or one when the query fails: the host's
    /// online threads, narrowed to the process's affinity mask on a host with a
    /// single processor group.
    ///
    /// `GetActiveProcessorCount` rather than `GetSystemInfo`, which counts
    /// processor group zero alone. The affinity mask describes one group, so a
    /// multi-group host keeps the online count.
    pub(super) fn hardware_threads() -> usize {
        // SAFETY: the entry takes a group selector and touches no memory.
        let online = unsafe { GetActiveProcessorCount(ALL_PROCESSOR_GROUPS) } as usize;
        if online == 0 {
            return 1;
        }
        // SAFETY: the entry takes no arguments and touches no memory.
        if unsafe { GetActiveProcessorGroupCount() } != 1 {
            return online;
        }
        let mut process_mask = 0usize;
        let mut system_mask = 0usize;
        // SAFETY: the pseudo-handle is always valid, and both masks are live
        // locals the call writes.
        let answered = unsafe {
            GetProcessAffinityMask(GetCurrentProcess(), &mut process_mask, &mut system_mask)
        } != 0;
        let allowed = if answered {
            super::allowed_from_mask(process_mask)
        } else {
            None
        };
        super::narrowed_to_allowed(online, allowed)
    }
}

#[cfg(not(any(unix, windows)))]
mod sys {
    /// A host this runtime has no query for is sized as a single-core one.
    pub(super) fn hardware_threads() -> usize {
        1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_hardware_threads_answers_at_least_one() {
        assert!(
            hardware_threads() >= 1,
            "a pool of zero carriers is no pool"
        );
    }

    /// A narrowed affinity mask narrows the pool's input: a taskset or cpuset
    /// bounds what the program can run on, whatever the host has online.
    #[cfg(target_os = "linux")]
    #[test]
    fn test_hardware_threads_follows_the_affinity_mask() {
        std::thread::spawn(|| {
            // SAFETY: `cpu_set_t` is a plain bit array, valid all-zero.
            let mut current: libc::cpu_set_t = unsafe { core::mem::zeroed() };
            let size = core::mem::size_of::<libc::cpu_set_t>();
            // SAFETY: `current` is live and `size` is its own size.
            assert_eq!(unsafe { libc::sched_getaffinity(0, size, &mut current) }, 0);
            let first = (0..size * 8)
                // SAFETY: `cpu` stays below the set's bit width, so the read is
                // inside `current`.
                .find(|cpu| unsafe { libc::CPU_ISSET(*cpu, &current) })
                .expect("a running thread may run on at least one cpu");
            // SAFETY: as above.
            let mut only_first: libc::cpu_set_t = unsafe { core::mem::zeroed() };
            // SAFETY: `first` was found below the set's bit width, so the write
            // is inside `only_first`.
            unsafe { libc::CPU_SET(first, &mut only_first) };
            // SAFETY: `only_first` is live and `size` is its own size.
            assert_eq!(unsafe { libc::sched_setaffinity(0, size, &only_first) }, 0);
            assert_eq!(
                sys::hardware_threads(),
                1,
                "a one-cpu mask still sized the pool from the online count"
            );
        })
        .join()
        .expect("the affinity probe thread");
    }

    #[test]
    fn test_hardware_threads_is_stable_across_calls() {
        assert_eq!(hardware_threads(), hardware_threads());
    }

    #[test]
    fn test_parse_override_reads_a_positive_integer() {
        assert_eq!(parse_override(Some("4")), Some(4));
        assert_eq!(
            parse_override(Some(" 8 ")),
            Some(8),
            "padding is not a value"
        );
    }

    #[test]
    fn test_parse_override_ignores_unset_unparsable_and_zero() {
        assert_eq!(parse_override(None), None, "unset is the ordinary case");
        assert_eq!(parse_override(Some("")), None);
        assert_eq!(parse_override(Some("many")), None);
        assert_eq!(
            parse_override(Some("-4")),
            None,
            "a negative count is not one"
        );
        assert_eq!(parse_override(Some("0")), None, "zero carriers is no pool");
    }

    #[test]
    fn test_parse_override_clamps_to_the_cap() {
        assert_eq!(
            parse_override(Some("100000")),
            Some(MAX_CARRIER_COUNT),
            "a count past the cap is a typo, and the request is still honoured \
             as far as it can be"
        );
    }

    #[test]
    fn test_default_count_leaves_one_core_on_a_multi_core_host() {
        assert_eq!(default_count(8), 7);
        // Far enough above the floor that `cores - 1` and the floor differ.
        assert_eq!(default_count(MIN_CARRIER_COUNT + 2), MIN_CARRIER_COUNT + 1);
    }

    #[test]
    fn test_narrowed_to_allowed_follows_the_mask_without_exceeding_the_host() {
        assert_eq!(narrowed_to_allowed(8, Some(2)), 2);
        assert_eq!(
            narrowed_to_allowed(4, Some(16)),
            4,
            "a mask wider than the online count cannot add threads"
        );
        assert_eq!(narrowed_to_allowed(8, None), 8, "no mask keeps the host");
        assert_eq!(narrowed_to_allowed(4, Some(0)), 1, "the floor is one");
    }

    #[test]
    fn test_allowed_from_mask_counts_set_bits_and_reads_empty_as_unreported() {
        assert_eq!(allowed_from_mask(0b1011), Some(3));
        assert_eq!(allowed_from_mask(usize::MAX), Some(usize::BITS as usize));
        assert_eq!(allowed_from_mask(0), None);
    }

    #[test]
    fn test_default_count_never_goes_below_the_floor() {
        assert_eq!(
            default_count(1),
            MIN_CARRIER_COUNT,
            "one carrier would make every wake local, which is a different pool"
        );
        assert_eq!(default_count(0), MIN_CARRIER_COUNT);
    }

    #[test]
    fn test_default_count_never_goes_past_the_cap() {
        assert_eq!(
            default_count(usize::MAX),
            MAX_CARRIER_COUNT,
            "the pool is paid for at every wake, so a huge host starts the cap \
             rather than one thread per core"
        );
    }
}
