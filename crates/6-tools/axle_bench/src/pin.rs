//! `--pin` — keep the measured programs on one core, at high priority.
//!
//! A program the scheduler migrates between cores pays for cold caches and a
//! different boost state on each move, and one that shares its core with a
//! background task waits for it; both show up as spread between runs. Pinning
//! removes the migration and, where the platform allows it, the preemption.
//!
//! The setting is applied to **this** process, after every variant is built:
//! a child process inherits its parent's affinity (and, on Windows, its
//! priority class) when it is spawned, so every measured run is pinned while
//! the compiles, which want every core, never were.
//!
//! The chosen core is the highest one the process may already run on: core 0
//! is where most systems route interrupts and their own housekeeping, and a
//! core outside the process's own mask would be refused.

/// What pinning achieved, for the report — a partial success is still worth
/// measuring with, but the user should know which half held.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pinned {
    /// The measured runs share one core.
    pub affinity: bool,
    /// The measured runs outrank ordinary processes.
    pub priority: bool,
}

/// Pin this process — and so every process it spawns from now on — to the
/// highest core it may run on, at raised priority where the platform permits.
pub fn pin_current_process() -> Pinned {
    platform::pin()
}

#[cfg(windows)]
mod platform {
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, GetProcessAffinityMask, SetPriorityClass, SetProcessAffinityMask,
        HIGH_PRIORITY_CLASS,
    };

    use super::Pinned;

    pub(super) fn pin() -> Pinned {
        // SAFETY: `GetCurrentProcess` returns a pseudo-handle that is always
        // valid for the calling process and needs no closing. The mask query
        // writes the two out-parameters it is handed, both live locals; the
        // setters only read their integer arguments. All report failure by
        // return value.
        unsafe {
            let me = GetCurrentProcess();
            let (mut allowed, mut system) = (0usize, 0usize);
            let affinity = GetProcessAffinityMask(me, &mut allowed, &mut system) != 0
                && highest_bit(allowed)
                    .is_some_and(|core| SetProcessAffinityMask(me, 1usize << core) != 0);
            let priority = SetPriorityClass(me, HIGH_PRIORITY_CLASS) != 0;
            Pinned { affinity, priority }
        }
    }

    /// The highest core `mask` allows, if it allows any.
    fn highest_bit(mask: usize) -> Option<u32> {
        (mask != 0).then(|| usize::BITS - 1 - mask.leading_zeros())
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use std::mem;

    use super::Pinned;

    /// The nice value the measured runs take: high enough to outrank ordinary
    /// work, short of the real-time range an administrator reserves.
    const RAISED_NICE: i32 = -10;

    pub(super) fn pin() -> Pinned {
        // SAFETY: `cpu_set_t` is plain data, zero-initialised and then filled
        // by `sched_getaffinity` for this process; the `CPU_*` macros index it
        // below `CPU_SETSIZE`, its capacity. `sched_setaffinity(0, …)` and
        // `setpriority` only read their arguments. All report failure by
        // return value.
        unsafe {
            let size = mem::size_of::<libc::cpu_set_t>();
            let mut allowed: libc::cpu_set_t = mem::zeroed();
            let affinity = libc::sched_getaffinity(0, size, &mut allowed) == 0
                && (0..libc::CPU_SETSIZE as usize)
                    .rev()
                    .find(|&core| libc::CPU_ISSET(core, &allowed))
                    .is_some_and(|core| {
                        let mut set: libc::cpu_set_t = mem::zeroed();
                        libc::CPU_SET(core, &mut set);
                        libc::sched_setaffinity(0, size, &set) == 0
                    });
            // Raising priority needs privileges an ordinary user lacks; a
            // refusal only leaves the affinity half in place.
            let priority = libc::setpriority(libc::PRIO_PROCESS, 0, RAISED_NICE) == 0;
            Pinned { affinity, priority }
        }
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
mod platform {
    use super::Pinned;

    pub(super) fn pin() -> Pinned {
        Pinned {
            affinity: false,
            priority: false,
        }
    }
}
