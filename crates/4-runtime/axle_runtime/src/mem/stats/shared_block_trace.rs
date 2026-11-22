//! The door the `Shared<T>` block cache reports its blocks through.
//!
//! Entry: every block [`crate::shared_cache`] hands out or takes back. Exit: the
//! cache's own allocation or release, preceded, in a profiled run only, by one
//! record of it.
//!
//! The cache is the runtime's own allocator, so no module-level redirect sees
//! it: without a record, a profile reports every object kept alive by a count
//! that never returns to zero as memory nobody holds. The record goes through a
//! hook the first profiling hook installs (`crate::profile_entry`). An
//! ordinary build installs none, so this door costs it one relaxed load, and
//! this module names no tracker, map or lock: those stay reachable only from the
//! profiler's side, which is what keeps them out of an unprofiled link. The
//! `--alloc-stats` tally never counts these blocks, so its balance is unchanged.

use crate::recorder_slot::RecorderSlot;

/// One `Shared<T>` block the cache handed out or took back.
#[derive(Debug, Clone, Copy)]
pub(crate) enum SharedBlockTrace {
    /// A block the cache served, with the byte count the request asked for.
    HandedOut {
        /// First byte of the block, its header.
        base: *mut u8,
        /// The total the request asked for, header included.
        bytes: usize,
    },
    /// The last release of a block's object: the cache takes the storage back.
    TakenBack {
        /// First byte of the block, its header.
        base: *mut u8,
    },
}

/// The slot the profiling hooks install into and the two doors below read.
pub(crate) static SHARED_BLOCKS: RecorderSlot<SharedBlockTrace> = RecorderSlot::empty();

/// Tell a profiled run that the cache handed out the `bytes`-byte block `base`.
pub(crate) fn trace_shared_block(base: *mut u8, bytes: usize) {
    SHARED_BLOCKS.record(SharedBlockTrace::HandedOut { base, bytes });
}

/// Tell a profiled run that the cache took the block `base` back. The partner of
/// [`trace_shared_block`].
pub(crate) fn untrace_shared_block(base: *mut u8) {
    SHARED_BLOCKS.record(SharedBlockTrace::TakenBack { base });
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::thread;

    use super::*;
    use crate::alloc_track::{forget_for_test, record_shared_block, seen_by_tracker, Seen};
    use crate::shared_cache::{axle_shared_cache_alloc, axle_shared_cache_free};

    /// A request total that rounds to a pooled class.
    const TOTAL: usize = 48;

    /// The tests flip the one process-wide slot, so they run one at a time.
    static SERIAL_SLOT_TESTS: Mutex<()> = Mutex::new(());

    /// With no hook installed the cache's two entry points leave the tracker's
    /// table untouched: the unprofiled path ends at the slot's load.
    #[test]
    fn test_cache_with_no_hook_installed_leaves_the_tracker_untouched() {
        let _serial = SERIAL_SLOT_TESTS
            .lock()
            .expect("a failed test poisons only itself");
        SHARED_BLOCKS.uninstall();
        thread::spawn(|| {
            // SAFETY: the block is ours for the round trip, freed with the same total.
            let block = unsafe { axle_shared_cache_alloc(TOTAL) };
            assert_eq!(seen_by_tracker(block), Seen::Never);
            // SAFETY: as above.
            unsafe { axle_shared_cache_free(block, TOTAL) };
            assert_eq!(seen_by_tracker(block), Seen::Never);
        })
        .join()
        .expect("the cache round trip does not panic");
    }

    /// With the hook installed the block is traced on the way out and untraced
    /// on the way back.
    #[test]
    fn test_cache_with_the_hook_installed_traces_and_untraces_the_block() {
        let _serial = SERIAL_SLOT_TESTS
            .lock()
            .expect("a failed test poisons only itself");
        SHARED_BLOCKS.uninstall();
        SHARED_BLOCKS.install(record_shared_block);
        thread::spawn(|| {
            // SAFETY: the block is ours for the round trip, freed with the same total.
            let block = unsafe { axle_shared_cache_alloc(TOTAL) };
            assert_eq!(seen_by_tracker(block), Seen::Live);
            // SAFETY: as above.
            unsafe { axle_shared_cache_free(block, TOTAL) };
            assert_eq!(seen_by_tracker(block), Seen::Returned);
            forget_for_test(block);
        })
        .join()
        .expect("the cache round trip does not panic");
        SHARED_BLOCKS.uninstall();
    }
}
