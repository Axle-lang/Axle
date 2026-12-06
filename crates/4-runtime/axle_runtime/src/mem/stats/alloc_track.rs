//! The address tracker behind the counting shims.
//!
//! Entry: every pointer a counting shim hands out or takes back. Exit: a
//! double free stopped at the call that made it, a per-call-path memory
//! charge, and the count of blocks that came back through a shim that never
//! handed them out.
//!
//! Split from the counters it serves because the two are different kinds of
//! thing: the counters are per-address atomics on the allocator's own path,
//! and this is a map behind a lock. That difference is the reason the whole
//! mechanism is a diagnostic build and not a permanent one; the
//! tracker is kept apart from the shims that call it.

use core::cell::Cell;
use core::sync::atomic::{AtomicU64, Ordering};
use std::collections::{HashMap, HashSet};

use libc::c_void;

use crate::hash::FxBuildHasher;
use crate::shared_block_trace::SharedBlockTrace;
use crate::sync::Mutex;
use crate::{diag, profile};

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
/// process allocated before it — or through a path it does not cover, a
/// pooled string among them — comes back through a counted `free` having
/// never been counted out. Reported as a number instead of guessed at.
pub(crate) static FOREIGN_FREES: AtomicU64 = AtomicU64::new(0);

/// Base addresses of string buffers whose allocation a counting shim saw and
/// whose release has not been seen yet.
///
/// A string release is counted only for a member: a buffer the runtime itself
/// built (concatenation, `toString`, a native's result) was never counted out,
/// so counting it back would put a release in the tally with no allocation
/// behind it. Apart from [`TRACKED`] on purpose — the recycler hands the same
/// address out again, and a tombstone kept for it would read the next
/// legitimate release as a double one.
///
/// An entry leaves only through [`take_counted_string`], which the recycler's
/// release door reaches on every string release, whichever runtime path made
/// it.
static COUNTED_STRINGS: Mutex<HashSet<usize, FxBuildHasher>> =
    Mutex::new(HashSet::with_hasher(FxBuildHasher::new()));

/// Record that the string buffer at `base` was allocated through a counting
/// shim. A null `base` (the allocation failed) is not recorded.
///
/// Under the re-entrance guard of [`outside_shim`]: the set allocates when it
/// grows, exactly as [`TRACKED`] does. A re-entrant call is the tracker's own
/// bookkeeping and records nothing.
pub(crate) fn note_counted_string(base: *mut u8) {
    if base.is_null() {
        return;
    }
    outside_shim_value(|| {
        COUNTED_STRINGS.lock().insert(base as usize);
    });
}

/// Whether the string buffer at `base` was allocated through a counting shim,
/// consuming the record: the answer is `true` once per allocation, so a release
/// is counted once.
///
/// Under the same re-entrance guard as [`note_counted_string`]; a re-entrant
/// call answers `false` and leaves the record in place.
pub(crate) fn take_counted_string(base: *mut u8) -> bool {
    outside_shim_value(|| COUNTED_STRINGS.lock().remove(&(base as usize)))
}

thread_local! {
    /// Whether this thread is already inside a shim.
    ///
    /// The load-bearing guard. The shims sit on the allocator's path, and [`TRACKED`] allocates
    /// when it grows — through Rust's global allocator, which calls
    /// `libc::malloc`, which the redirect covers because it redirects the
    /// *linked module* and not merely user code. An `insert` that grows would
    /// re-enter the shim and take the same lock: a deadlock, in a diagnostic
    /// build, somewhere nobody would look for one.
    ///
    /// `const` initialiser so the thread-local itself allocates nothing on
    /// first touch — the same hazard one level down.
    static IN_SHIM: Cell<bool> = const { Cell::new(false) };
}

/// Run `f` unless this thread is already inside a shim.
///
/// The re-entrant call is *dropped*, not queued: it is the tracker's own
/// bookkeeping allocation, which is not part of the program's memory
/// behaviour and must not be counted as if it were.
fn outside_shim(f: impl FnOnce()) {
    outside_shim_value(f);
}

/// [`outside_shim`] for a body that answers: a re-entrant call yields the
/// type's default (`false` for a membership answer, which counts nothing).
fn outside_shim_value<R: Default>(f: impl FnOnce() -> R) -> R {
    IN_SHIM.with(|flag| {
        if flag.get() {
            return R::default();
        }
        flag.set(true);
        let _inside = ShimExit { flag };
        f()
    })
}

/// Clears the re-entrancy flag when the body leaves, however it leaves: a body
/// that unwound would otherwise keep the thread's tracker disabled for good.
struct ShimExit<'a> {
    flag: &'a Cell<bool>,
}

impl Drop for ShimExit<'_> {
    fn drop(&mut self) {
        self.flag.set(false);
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
/// seen it back, and answer whether it did.
///
/// For a release made outside the shims, which counts only a block they counted
/// out. The test and the tombstone are one critical section, so two threads
/// releasing the same block cannot both find it live. A block never handed out,
/// or already returned, answers `false` and is left as it was: neither is a
/// foreign free nor a double one, since no shim took part.
///
/// Lock order as in [`track_free`]: the call path is read before [`TRACKED`] is
/// taken and the charge is returned after it is dropped, so the call tree's lock
/// is never requested under the tracker's. Under the lock the slot is
/// overwritten in place, which allocates nothing; the re-entrance guard is the
/// one every tracker entry takes, and a re-entrant call answers `false`.
pub(crate) fn take_live(ptr: *mut c_void) -> bool {
    if ptr.is_null() {
        return false;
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
        taken.is_some()
    })
}

/// What the profiler installs to hear of a `Shared<T>` block the runtime's block
/// cache hands out or takes back, so a profile charges it to the path that ran
/// its `share new`. The `--alloc-stats` tally never counts these blocks.
pub(crate) fn record_shared_block(trace: SharedBlockTrace) {
    match trace {
        SharedBlockTrace::HandedOut { base, bytes } => track_alloc(base.cast(), bytes as u64),
        SharedBlockTrace::TakenBack { base } => track_free(base.cast()),
    }
}

/// Record that `ptr` was returned, and abort if it was returned already.
///
/// The abort is the point. A double free is undefined behaviour from the
/// moment it happens, and what it does afterwards is the allocator's choice —
/// glibc often notices and aborts with a message about its own internals,
/// and often does not. Stopping here says which address, on the call that did
/// it, before the heap is in a state nobody can read.
pub(crate) fn track_free(ptr: *mut c_void) {
    if ptr.is_null() {
        return;
    }
    outside_shim(|| {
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
            Release::Balanced => {}
            Release::Double => abort_double_free(ptr, previous),
            Release::Foreign => {
                FOREIGN_FREES.fetch_add(1, Ordering::Relaxed);
            }
        }
    });
}

/// Tombstone `ptr` and answer what the tracker last saw there.
///
/// A block returned twice keeps the call path of its *first* release, which is
/// the one a double free has to name. The current path is read before the lock
/// is taken, for the order [`track_alloc`] keeps: the call tree's lock is never
/// requested while the tracker's is held.
fn mark_returned(ptr: *mut c_void) -> Option<Slot> {
    let here = profile::current_path();
    let mut tracked = TRACKED.lock();
    let previous = tracked.get(&(ptr as usize)).copied();
    let tombstone = match previous {
        Some(already_freed @ Slot::Freed { .. }) => already_freed,
        Some(Slot::Live(origin)) => Slot::Freed {
            origin,
            freed_by: here,
        },
        None => Slot::Freed {
            origin: Origin::UNPLACED,
            freed_by: here,
        },
    };
    tracked.insert(ptr as usize, tombstone);
    previous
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

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use libc::c_void;

    use super::{mark_returned, outside_shim, Origin, Release, Slot, TRACKED};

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
        assert!(!super::take_live(block));
        assert!(!super::take_live(core::ptr::null_mut()));
        assert!(TRACKED.lock().get(&FAKE_ADDRESS).is_none());

        super::track_alloc(block, 8);
        assert!(super::take_live(block));
        assert!(
            !super::take_live(block),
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

    /// The guard the tracker cannot work without: a shim that re-enters —
    /// which is what the map's own growth allocation does — must be dropped,
    /// not queued. Queued, it would take a lock this thread already holds.
    #[test]
    fn test_outside_shim_drops_a_re_entrant_call() {
        let mut outer = 0;
        let mut inner = 0;
        outside_shim(|| {
            outer += 1;
            outside_shim(|| inner += 1);
        });
        assert_eq!(outer, 1);
        assert_eq!(inner, 0, "the re-entrant call must not run");

        // And the flag is cleared on the way out, or every later call is lost.
        let mut after = 0;
        outside_shim(|| after += 1);
        assert_eq!(after, 1);
    }

    /// The string-membership set honours the same guard: a re-entrant take
    /// answers `false` and leaves the record, and a re-entrant note records
    /// nothing. Without the guard the inner take would consume the record.
    #[test]
    fn test_counted_string_set_drops_re_entrant_calls() {
        const FAKE_BASE: usize = 0xA11C_0003_0000;
        const FAKE_REENTRANT_BASE: usize = 0xA11C_0004_0000;
        let base = FAKE_BASE as *mut u8;
        let reentrant = FAKE_REENTRANT_BASE as *mut u8;

        super::note_counted_string(base);
        outside_shim(|| {
            assert!(!super::take_counted_string(base));
            super::note_counted_string(reentrant);
        });
        assert!(super::take_counted_string(base), "the record survived");
        assert!(!super::take_counted_string(base), "taken once");
        assert!(!super::take_counted_string(reentrant), "never recorded");
        assert!(!super::take_counted_string(core::ptr::null_mut()));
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

    /// A body that unwinds leaves the thread's tracker enabled: the flag is
    /// cleared on the way out, not by the body's last statement.
    #[test]
    fn test_outside_shim_a_panicking_body_does_not_disable_the_tracker() {
        let unwound = std::panic::catch_unwind(|| outside_shim(|| panic!("body failed")));
        assert!(unwound.is_err());
        let mut ran = false;
        outside_shim(|| ran = true);
        assert!(ran, "the flag stayed set after the body unwound");
    }
}
