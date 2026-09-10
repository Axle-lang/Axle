//! A thread-local value that is handed back on demand instead of by a
//! destructor.
//!
//! Every per-thread cache in this runtime rides one. The reason is not
//! style: a `thread_local!` whose value has drop glue makes the compiler
//! emit a TLS teardown callback, the PE's TLS directory references it,
//! and the linker therefore keeps it as a **root** `/OPT:REF` cannot
//! discard. That root reaches std's TLS teardown, the panic hook, the
//! backtrace printer and the symbol demangler, and it is kept in every
//! binary the compiler produces — including one whose `main` is
//! `return 0`, since the edge is followed at link time whether or not the
//! callback ever runs. One such callback anywhere in the crate is enough,
//! because a staticlib fuses its codegen units into a single object. The
//! measurement is in `.claude/roadmap/perf.md` §6.9.
//!
//! A `LazySlot<T>` holds a raw pointer, so it has no drop glue whatever
//! `T` is, and it is `const`-constructible — both required for the
//! `thread_local!` to cost nothing. The value is minted on first use and
//! released by [`LazySlot::clear`], which
//! [`crate::thread_teardown::run`] calls at the end of the body of every
//! thread the runtime spawns.
//!
//! **Single mutator, no reentrancy.** [`LazySlot::with`] hands out a
//! `&mut T` for the closure's duration; a closure that re-enters `with`
//! on the *same* slot would alias it. That is the invariant every caller
//! here already documents for its own accessor, and it is why the slot
//! carries no borrow flag: the check would cost a branch on the
//! allocation hot path and prove nothing the callers do not already
//! guarantee.

use std::cell::Cell;
use std::ptr;

/// A per-thread `T`, created on demand and released explicitly.
pub(crate) struct LazySlot<T> {
    /// Null until first use. `Cell<*mut T>` owns nothing, so the slot has
    /// no drop glue however large or resource-holding `T` is.
    ptr: Cell<*mut T>,
}

impl<T> LazySlot<T> {
    /// An empty slot. `const` so the `thread_local!` initialiser is a
    /// constant — a lazy initialiser would itself need a teardown hook.
    pub(crate) const fn new() -> Self {
        Self {
            ptr: Cell::new(ptr::null_mut()),
        }
    }

    /// Run `f` against this thread's value, building it with `init` on
    /// first use.
    ///
    /// `init` runs before the pointer is published, so a re-entrant use from
    /// inside it sees an empty slot and builds a second value. The slot keeps
    /// whichever arrived first and **drops** the other, rather than
    /// overwriting the pointer and stranding it: what these slots hold is a
    /// `Poller` and an arena, so a stranded one is a leaked OS descriptor and
    /// a leaked heap, not a spare allocation. `init` is still expected to be a
    /// plain constructor — the re-check is what keeps the mistake cheap, not a
    /// licence for it.
    pub(crate) fn with<R>(&self, init: impl FnOnce() -> T, f: impl FnOnce(&mut T) -> R) -> R {
        let mut p = self.ptr.get();
        if p.is_null() {
            let fresh = Box::into_raw(Box::new(init()));
            p = self.ptr.get();
            if p.is_null() {
                self.ptr.set(fresh);
                p = fresh;
            } else {
                // SAFETY: `fresh` came from `Box::into_raw` immediately above
                // and was never published, so nothing else can hold it.
                drop(unsafe { Box::from_raw(fresh) });
            }
        }
        // SAFETY: `p` is non-null and was produced by `Box::into_raw` on
        // this thread; the slot is this thread's alone, so the `&mut`
        // that lives only for `f` is the single live reference (see the
        // module header's no-reentrancy invariant).
        f(unsafe { &mut *p })
    }

    /// Run `f` against this thread's value **only if it exists**, without
    /// building one. For a teardown, or a query that must not make a
    /// thread pay for a cache it never used.
    pub(crate) fn with_existing<R>(&self, f: impl FnOnce(&mut T) -> R) -> Option<R> {
        let p = self.ptr.get();
        if p.is_null() {
            return None;
        }
        // SAFETY: as in `with`.
        Some(f(unsafe { &mut *p }))
    }

    /// Drop this thread's value and forget it.
    ///
    /// Idempotent, and a no-op on a thread that never built one: the
    /// pointer is cleared *before* the box is reconstructed, so nothing
    /// can reach a half-dropped value and a second call finds null.
    pub(crate) fn clear(&self) {
        let p = self.ptr.replace(ptr::null_mut());
        if p.is_null() {
            return;
        }
        // SAFETY: `p` came from `Box::into_raw` in `with`, the slot is
        // this thread's alone, and it is cleared above so no second
        // reconstruction of the same pointer can happen.
        drop(unsafe { Box::from_raw(p) });
    }
}

#[cfg(test)]
mod tests {
    use std::fs::File;
    use std::mem;
    use std::thread;

    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// A re-entrant `init` builds a second value; the slot must **drop** the
    /// loser rather than overwrite its pointer. What these slots hold is a
    /// `Poller` and an arena, so a stranded one is a leaked OS descriptor and
    /// a leaked heap — and nothing observes it, because the slot still works.
    #[test]
    fn test_a_reentrant_init_drops_the_loser_instead_of_stranding_it() {
        /// Counts its own drops, so a value nothing releases is visible.
        struct Tracked(u32);
        impl Drop for Tracked {
            fn drop(&mut self) {
                DROPS.fetch_add(1, Ordering::Relaxed);
            }
        }
        static DROPS: AtomicUsize = AtomicUsize::new(0);

        let slot: LazySlot<Tracked> = LazySlot::new();
        let seen = slot.with(
            || {
                // The mistake this guards: `init` reaching the same slot. It
                // sees it empty and builds its own value, which the outer call
                // must not simply write over.
                slot.with(|| Tracked(1), |inner| inner.0);
                Tracked(2)
            },
            |held| held.0,
        );
        // The **first** value published wins, and it must: the inner call was
        // handed a `&mut` to it, so keeping the outer one instead would have
        // meant that reference outlived what the slot holds.
        assert_eq!(seen, 1, "the first value published must be the one kept");
        assert_eq!(
            DROPS.load(Ordering::Relaxed),
            1,
            "the value the slot did not keep was stranded, not dropped"
        );

        slot.clear();
        assert_eq!(
            DROPS.load(Ordering::Relaxed),
            2,
            "clear must drop the kept value"
        );
    }

    #[test]
    fn test_a_fresh_slot_holds_nothing() {
        let slot: LazySlot<Vec<u8>> = LazySlot::new();
        assert!(slot.with_existing(|v| v.len()).is_none());
    }

    #[test]
    fn test_the_value_is_built_once_and_then_reused() {
        static BUILDS: AtomicUsize = AtomicUsize::new(0);
        let slot: LazySlot<Vec<u8>> = LazySlot::new();
        let init = || {
            BUILDS.fetch_add(1, Ordering::Relaxed);
            Vec::new()
        };
        slot.with(init, |v| v.push(1));
        slot.with(init, |v| v.push(2));
        assert_eq!(BUILDS.load(Ordering::Relaxed), 1, "built more than once");
        assert_eq!(slot.with_existing(|v| v.clone()), Some(vec![1, 2]));
        slot.clear();
    }

    #[test]
    fn test_clear_forgets_the_value_and_runs_twice() {
        let slot: LazySlot<Vec<u8>> = LazySlot::new();
        slot.with(Vec::new, |v| v.push(7));
        slot.clear();
        assert!(
            slot.with_existing(|v| v.len()).is_none(),
            "clear must forget the value, not empty it"
        );
        // The second call finds a null pointer; reconstructing a `Box`
        // from it would be the double free this ordering prevents.
        slot.clear();
    }

    #[test]
    fn test_a_slot_rebuilds_after_being_cleared() {
        // A thread that keeps working after a teardown gets a fresh
        // value rather than a dangling one.
        let slot: LazySlot<Vec<u8>> = LazySlot::new();
        slot.with(Vec::new, |v| v.push(1));
        slot.clear();
        slot.with(Vec::new, |v| v.push(2));
        assert_eq!(slot.with_existing(|v| v.clone()), Some(vec![2]));
        slot.clear();
    }

    /// The property the whole type exists for: the slot itself owns
    /// nothing, so no destructor is emitted for it however
    /// resource-holding `T` is.
    #[test]
    fn test_the_slot_has_no_drop_glue() {
        assert!(!mem::needs_drop::<LazySlot<Vec<String>>>());
        assert!(!mem::needs_drop::<LazySlot<File>>());
    }

    #[test]
    fn test_two_threads_hold_two_values() {
        thread_local! {
            static SLOT: LazySlot<Vec<u8>> = const { LazySlot::new() };
        }
        SLOT.with(|s| s.with(Vec::new, |v| v.push(1)));
        let other = thread::spawn(|| {
            SLOT.with(|s| {
                assert!(
                    s.with_existing(|v| v.len()).is_none(),
                    "a slot is per-thread; a sibling's value must be invisible"
                );
                s.with(Vec::new, |v| v.push(9));
                let seen = s.with_existing(|v| v.clone());
                s.clear();
                seen
            })
        })
        .join()
        .expect("the sibling thread completes");
        assert_eq!(other, Some(vec![9]));
        assert_eq!(SLOT.with(|s| s.with_existing(|v| v.clone())), Some(vec![1]));
        SLOT.with(|s| s.clear());
    }
}
