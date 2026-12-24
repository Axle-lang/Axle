//! The address tracker behind the counting shims.
//!
//! Entry: every pointer a counting shim hands out or takes back. Exit: a
//! double free stopped at the call that made it, a per-call-path memory
//! charge, the size of each block still out, and the count of blocks that came
//! back through a shim that never handed them out.
//!
//! Split from the counters it serves because the two are different kinds of
//! thing: the counters are per-address atomics on the allocator's own path,
//! and this is a map behind a lock. That difference is the reason the whole
//! mechanism is a diagnostic build and not a permanent one; the
//! tracker is kept apart from the shims that call it.

mod counted_strings;
mod shim_guard;

use core::sync::atomic::{AtomicU64, Ordering};
use std::collections::HashMap;

use libc::c_void;

use crate::hash::FxBuildHasher;
use crate::shared_block_trace::SharedBlockTrace;
use crate::sync::Mutex;
use crate::{diag, profile};
pub(crate) use counted_strings::{
    for_each_counted_string, note_counted_string, take_counted_string,
};
use shim_guard::{outside_shim, outside_shim_value};

/// Where a block came from: what it cost and which call path asked for it.
///
/// The size is kept because `free` is handed a pointer alone: without it
/// nothing could say how much a release gave back, and "live bytes per call
/// path" — the number that separates a site that churns from a site that
/// retains — could not be computed at all. The node is `None` when no
/// instrumented function was on the stack, which is the runtime's own
/// start-up.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Origin {
    node: Option<profile::CallPath>,
    bytes: u64,
}

impl Origin {
    /// A block nothing is known about: handed out through no counted shim.
    const UNPLACED: Origin = Origin {
        node: None,
        bytes: 0,
    };
}

/// What the tracker last saw at an address.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Slot {
    /// Handed out and not yet returned.
    Live(Origin),
    /// Returned. Kept rather than erased, because an erased address and an
    /// address never seen are the same absence — and they are opposite
    /// answers: the first is a double free, the second is a block this
    /// process allocated somewhere the redirect does not cover.
    ///
    /// The origin stays, and so does the call path that returned the block
    /// first: a double free names an address, and the address alone says
    /// neither which object it was nor who gave it back.
    Freed {
        origin: Origin,
        freed_by: Option<profile::CallPath>,
    },
}

impl Slot {
    /// Where the block came from, live or returned.
    fn origin(self) -> Origin {
        match self {
            Slot::Live(origin) | Slot::Freed { origin, .. } => origin,
        }
    }

    /// The call path that returned the block first, once it has been returned.
    fn freed_by(self) -> Option<profile::CallPath> {
        match self {
            Slot::Live(_) => None,
            Slot::Freed { freed_by, .. } => freed_by,
        }
    }
}

/// Every address the counting shims have handed out or taken back.
///
/// A lock rather than atomics, and that is the reason this tracking is a
/// diagnostic build and not a permanent one: the map is the only structure
/// here that cannot be a per-address atomic.
///
/// [`crate::sync::Mutex`] and a plain `static`, not `LazyLock`: the
/// constructor is `const`, so the map needs no first-use gate — and the gate
/// is what named `std`'s `Once`, its poisoning path, and the panic printer
/// behind them, from an object that every compiled program links whether or
/// not it was ever built with `--alloc-stats`. Keyed by address and hashed
/// with the crate's own [`FxBuildHasher`] for the same reason: `RandomState`
/// seeds itself from the OS, and an address the allocator chose is not input
/// an attacker supplies.
static TRACKED: Mutex<HashMap<usize, Slot, FxBuildHasher>> =
    Mutex::new(HashMap::with_hasher(FxBuildHasher::new()));

/// Blocks returned through a shim that never handed them out.
///
/// Not an error. The redirect covers the linked module, so a block the
/// process allocated before it — or through a path it does not cover — comes
/// back through a counted `free` having never been counted out. Reported as its
/// own number and left out of the releases, which speak of known blocks only.
pub(crate) static FOREIGN_FREES: AtomicU64 = AtomicU64::new(0);

/// What a release through a shim turned out to be.
#[must_use]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Returned {
    /// A block the tracker handed out, at the size it was asked for.
    Known {
        /// The requested size.
        bytes: u64,
    },
    /// A null pointer: no block at all.
    Nothing,
    /// A block no shim handed out.
    Foreign,
    /// The tracker's own re-entrant bookkeeping, which it cannot look up.
    #[default]
    Unwatched,
}

impl Returned {
    /// Whether the release belongs in the tally: only a block that was counted
    /// on the way out, or one the tracker could not look up.
    pub(crate) fn is_counted(self) -> bool {
        match self {
            Returned::Known { .. } | Returned::Unwatched => true,
            Returned::Nothing | Returned::Foreign => false,
        }
    }
}

/// Record that `ptr` was handed out.
///
/// Overwrites a tombstone: an allocator reuses addresses, so the same address
/// coming back out is a new block and its predecessor's tombstone must go —
/// or the first legitimate `free` of the recycled block reads as a double one.
pub(crate) fn track_alloc(ptr: *mut c_void, bytes: u64) {
    if ptr.is_null() {
        return;
    }
    outside_shim(|| {
        // Charged to the call path *before* the map is touched: the charge is
        // what a profiling build is for, and it is the answer that survives
        // even if the address bookkeeping below turns out to be wrong.
        let node = profile::note_alloc(bytes);
        TRACKED
            .lock()
            .insert(ptr as usize, Slot::Live(Origin { node, bytes }));
    });
}

/// Record that `ptr` was returned if a counting shim handed it out and has not
/// seen it back, and answer the size it was asked for when it did.
///
/// For a release made outside the shims, which counts only a block they counted
/// out. The test and the tombstone are one critical section, so two threads
/// releasing the same block cannot both find it live. A block never handed out,
/// or already returned, answers `None` and is left as it was: neither is a
/// foreign free nor a double one, since no shim took part.
///
/// Lock order as in [`track_free`]: the call path is read before [`TRACKED`] is
/// taken and the charge is returned after it is dropped, so the call tree's lock
/// is never requested under the tracker's. Under the lock the slot is
/// overwritten in place, which allocates nothing; the re-entrance guard is the
/// one every tracker entry takes, and a re-entrant call answers `None`.
pub(crate) fn take_live(ptr: *mut c_void) -> Option<u64> {
    if ptr.is_null() {
        return None;
    }
    outside_shim_value(|| {
        let here = profile::current_path();
        let taken = {
            let mut tracked = TRACKED.lock();
            match tracked.get_mut(&(ptr as usize)) {
                Some(slot) => match *slot {
                    Slot::Live(origin) => {
                        *slot = Slot::Freed {
                            origin,
                            freed_by: here,
                        };
                        Some(origin)
                    }
                    Slot::Freed { .. } => None,
                },
                None => None,
            }
        };
        if let Some(Origin {
            node: Some(charged),
            bytes,
        }) = taken
        {
            charged.release(bytes);
        }
        taken.map(|origin| origin.bytes)
    })
}

/// The size of the block at `ptr`, while a shim has it out.
pub(crate) fn live_bytes(ptr: *mut c_void) -> Option<u64> {
    outside_shim_value(|| match TRACKED.lock().get(&(ptr as usize)) {
        Some(Slot::Live(origin)) => Some(origin.bytes),
        Some(Slot::Freed { .. }) | None => None,
    })
}

/// Show `visit` the size of every block a shim has out.
pub(crate) fn for_each_live_block(mut visit: impl FnMut(u64)) {
    outside_shim(|| {
        for slot in TRACKED.lock().values() {
            match slot {
                Slot::Live(origin) => visit(origin.bytes),
                Slot::Freed { .. } => {}
            }
        }
    });
}

/// What the profiler installs to hear of a `Shared<T>` block the runtime's block
/// cache hands out or takes back, so a profile charges it to the path that ran
/// its `share new`. The `--alloc-stats` tally never counts these blocks.
pub(crate) fn record_shared_block(trace: SharedBlockTrace) {
    match trace {
        SharedBlockTrace::HandedOut { base, bytes } => track_alloc(base.cast(), bytes as u64),
        SharedBlockTrace::TakenBack { base } => {
            // The tally never counts these blocks, so the answer has no reader.
            let _ = track_free(base.cast());
        }
    }
}

/// Record that `ptr` was returned, abort if it was returned already, and say
/// what the release was.
///
/// The abort is the point. A double free is undefined behaviour from the
/// moment it happens, and what it does afterwards is the allocator's choice —
/// glibc often notices and aborts with a message about its own internals,
/// and often does not. Stopping here says which address, on the call that did
/// it, before the heap is in a state nobody can read.
pub(crate) fn track_free(ptr: *mut c_void) -> Returned {
    if ptr.is_null() {
        return Returned::Nothing;
    }
    outside_shim_value(|| {
        let previous = mark_returned(ptr);
        // Returned to the node that asked for it, not to the one doing the
        // freeing: a buffer is usually released somewhere other than where it
        // was made, and charging the release to the releasing path would let
        // the two cancel in the wrong places.
        if let Some(Slot::Live(Origin {
            node: Some(charged),
            bytes,
        })) = previous
        {
            charged.release(bytes);
        }
        match Release::of(previous) {
            Release::Balanced => Returned::Known {
                bytes: previous.map_or(0, |slot| slot.origin().bytes),
            },
            Release::Double => abort_double_free(ptr, previous),
            Release::Foreign => {
                FOREIGN_FREES.fetch_add(1, Ordering::Relaxed);
                Returned::Foreign
            }
        }
    })
}

/// Tombstone `ptr` and answer what the tracker last saw there.
///
/// An address the tracker never saw is left out: a tombstone for it would read
/// the next release of whatever the allocator places there as a double free.
/// A block returned twice keeps the call path of its *first* release, which is
/// the one a double free has to name. The current path is read before the lock
/// is taken, for the order [`track_alloc`] keeps: the call tree's lock is never
/// requested while the tracker's is held.
fn mark_returned(ptr: *mut c_void) -> Option<Slot> {
    let here = profile::current_path();
    let mut tracked = TRACKED.lock();
    let slot = tracked.get_mut(&(ptr as usize))?;
    let previous = *slot;
    if let Slot::Live(origin) = previous {
        *slot = Slot::Freed {
            origin,
            freed_by: here,
        };
    }
    Some(previous)
}

/// Stop at the second release of a block, saying which block it was: its size
/// and the call paths that allocated it, returned it first, and are returning
/// it again. The paths are `fn_id` chains, which only a profiling build records.
///
/// Through `diag`, not `eprintln!`: the macro reaches `std::io::stdio` — an
/// edge every compiled program links — and it allocates, here, while this
/// thread already holds the tracker's re-entrance guard.
fn abort_double_free(ptr: *mut c_void, tombstone: Option<Slot>) -> ! {
    const UNRECORDED: &str = "not recorded: build with `axle profile`";
    let origin = tombstone.map_or(Origin::UNPLACED, Slot::origin);
    let allocated = origin.node.and_then(profile::CallPath::call_path);
    let first = tombstone
        .and_then(Slot::freed_by)
        .and_then(profile::CallPath::call_path);
    let second = profile::current_path().and_then(profile::CallPath::call_path);
    diag::abort_with_diag(format_args!(
        "DOUBLE FREE of {ptr:p} ({} bytes) — this block was already returned to the allocator. Aborting at the second release.
  allocated at fn_id path [{}]
  first freed at   [{}]
  freed again at   [{}]",
        origin.bytes,
        allocated.as_deref().unwrap_or(UNRECORDED),
        first.as_deref().unwrap_or(UNRECORDED),
        second.as_deref().unwrap_or(UNRECORDED),
    ))
}

/// What a release of an address the tracker last saw as `previous` is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Release {
    /// The block was handed out and is coming back. The ordinary case.
    Balanced,
    /// It came back already.
    Double,
    /// It was never handed out through a counted shim.
    Foreign,
}

impl Release {
    /// Classify a release from what the tracker last recorded at its address.
    ///
    /// Split out from the shim it serves so the three answers can be exercised:
    /// the shim cannot be called from a test — its double-free arm aborts the
    /// process, which is the whole point of it — and a refusal never shown to
    /// fire is not a refusal.
    fn of(previous: Option<Slot>) -> Release {
        match previous {
            Some(Slot::Live(_)) => Release::Balanced,
            Some(Slot::Freed { .. }) => Release::Double,
            None => Release::Foreign,
        }
    }
}

/// What the tracker last saw at an address, as a test reads it.
#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Seen {
    /// No entry: no shim or hook ever reported the address.
    Never,
    /// Handed out and not yet returned.
    Live,
    /// Returned.
    Returned,
}

/// What the tracker holds at `ptr`.
#[cfg(test)]
pub(crate) fn seen_by_tracker(ptr: *mut u8) -> Seen {
    match TRACKED.lock().get(&(ptr as usize)) {
        None => Seen::Never,
        Some(Slot::Live(_)) => Seen::Live,
        Some(Slot::Freed { .. }) => Seen::Returned,
    }
}

/// Erase the tracker's entry at `ptr`, so a test leaves no tombstone for a later
/// block the allocator places at the same address.
#[cfg(test)]
pub(crate) fn forget_for_test(ptr: *mut u8) {
    TRACKED.lock().remove(&(ptr as usize));
}

/// A libc block at an address no shim ever saw, for the tests of a foreign
/// release.
///
/// The allocator hands the address of a returned block out again, and the
/// tombstone there would make the release a double one. The addresses turned down
/// are held until a fresh one comes, or the same one would come back.
#[cfg(test)]
pub(crate) fn block_no_shim_saw(size: usize) -> *mut c_void {
    let mut turned_down = Vec::new();
    let fresh = loop {
        // SAFETY: a plain allocation, released below or by the caller.
        let block = unsafe { libc::malloc(size) };
        assert!(!block.is_null(), "out of memory");
        if !TRACKED.lock().contains_key(&(block as usize)) {
            break block;
        }
        turned_down.push(block);
    };
    for block in turned_down {
        // SAFETY: allocated above, released once.
        unsafe { libc::free(block) };
    }
    fresh
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use libc::c_void;

    use super::{mark_returned, Origin, Release, Returned, Slot, TRACKED};

    /// A live block, with the fields the classification does not read.
    ///
    /// The size and the call path are what a *charge* needs; a release's
    /// classification is decided by the variant alone, and spelling both out
    /// at nine call sites would suggest otherwise.
    fn live() -> Slot {
        Slot::Live(Origin::UNPLACED)
    }

    /// Only a block handed out and not yet returned is taken, and only once; a
    /// never-seen block and null are not taken and leave no tombstone behind.
    #[test]
    fn test_take_live_takes_a_handed_out_block_once() {
        const FAKE_ADDRESS: usize = 0xA11C_0002_0000;
        let block = FAKE_ADDRESS as *mut c_void;
        assert_eq!(super::take_live(block), None);
        assert_eq!(super::take_live(core::ptr::null_mut()), None);
        assert!(TRACKED.lock().get(&FAKE_ADDRESS).is_none());

        super::track_alloc(block, 8);
        assert_eq!(super::live_bytes(block), Some(8));
        assert_eq!(super::take_live(block), Some(8));
        assert_eq!(super::live_bytes(block), None);
        assert_eq!(
            super::take_live(block),
            None,
            "a second release finds a tombstone"
        );
        assert!(matches!(
            TRACKED.lock().get(&FAKE_ADDRESS),
            Some(Slot::Freed { .. })
        ));
        TRACKED.lock().remove(&FAKE_ADDRESS);
    }

    /// A returned block, with the fields the classification does not read.
    fn freed() -> Slot {
        Slot::Freed {
            origin: Origin::UNPLACED,
            freed_by: None,
        }
    }

    /// The three answers, which is the whole of the classification. A release
    /// of a live block is ordinary; of a tombstoned one is the abort; of an
    /// address never handed out is coverage, not a defect — the redirect
    /// covers the linked module, so a block allocated outside it comes back
    /// through a counted `free` having never been counted out.
    #[test]
    fn test_release_of_tells_the_three_releases_apart() {
        assert_eq!(Release::of(Some(live())), Release::Balanced);
        assert_eq!(Release::of(Some(freed())), Release::Double);
        assert_eq!(Release::of(None), Release::Foreign);
    }

    /// An allocator reuses addresses, so a tombstone must be lifted when the
    /// same address comes back out — or the first legitimate release of the
    /// recycled block reads as a double one. The map is the mechanism: an
    /// `insert` of `Live` overwrites whatever was there.
    #[test]
    fn test_a_reallocated_address_is_live_again_not_a_double_free() {
        let mut map: HashMap<usize, Slot> = HashMap::new();
        let addr = 0x1000usize;

        assert_eq!(Release::of(map.insert(addr, live())), Release::Foreign);
        assert_eq!(Release::of(map.insert(addr, freed())), Release::Balanced);
        assert_eq!(Release::of(map.insert(addr, freed())), Release::Double);

        // The allocator hands the same address back out.
        map.insert(addr, live());
        assert_eq!(
            Release::of(map.insert(addr, freed())),
            Release::Balanced,
            "a recycled block's first release is not its predecessor's second"
        );
    }

    /// A release says what it was: a block it handed out at its size, nothing
    /// for null, and a block it never saw as foreign, leaving no tombstone, so
    /// a later release of the same address is foreign again and not a double
    /// free.
    #[test]
    fn test_track_free_tells_known_null_and_foreign_apart() {
        let _serial = crate::alloc_stats::SERIAL_COUNTER_TESTS
            .lock()
            .expect("a failed test poisons only itself");
        const FAKE_KNOWN: usize = 0xA11C_0105_0000;
        const FAKE_FOREIGN: usize = 0xA11C_0106_0000;
        let known = FAKE_KNOWN as *mut c_void;
        let foreign = FAKE_FOREIGN as *mut c_void;

        super::track_alloc(known, 24);
        assert_eq!(super::track_free(known), Returned::Known { bytes: 24 });
        assert_eq!(super::track_free(core::ptr::null_mut()), Returned::Nothing);
        assert_eq!(super::track_free(foreign), Returned::Foreign);
        assert_eq!(super::track_free(foreign), Returned::Foreign);
        assert!(TRACKED.lock().get(&FAKE_FOREIGN).is_none());
        TRACKED.lock().remove(&FAKE_KNOWN);
    }

    /// Only a release of a counted or unwatched block belongs in the tally.
    #[test]
    fn test_returned_counts_only_known_and_unwatched() {
        assert!(Returned::Known { bytes: 0 }.is_counted());
        assert!(Returned::Unwatched.is_counted());
        assert!(!Returned::Nothing.is_counted());
        assert!(!Returned::Foreign.is_counted());
    }

    /// A tombstone keeps what a double free has to name: the block's size, and
    /// the first release stays the first however often the address comes back.
    #[test]
    fn test_mark_returned_keeps_the_size_in_the_tombstone() {
        const FAKE_ADDRESS: usize = 0xA11C_0001_0000;
        const BLOCK_BYTES: u64 = 272;
        TRACKED.lock().insert(
            FAKE_ADDRESS,
            Slot::Live(Origin {
                node: None,
                bytes: BLOCK_BYTES,
            }),
        );

        let first = mark_returned(FAKE_ADDRESS as *mut c_void);
        assert_eq!(Release::of(first), Release::Balanced);

        let second = mark_returned(FAKE_ADDRESS as *mut c_void);
        assert_eq!(Release::of(second), Release::Double);
        assert_eq!(second.map(|slot| slot.origin().bytes), Some(BLOCK_BYTES));
        TRACKED.lock().remove(&FAKE_ADDRESS);
    }
}
