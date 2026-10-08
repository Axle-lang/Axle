//! A thread-local value released on demand instead of by a destructor.
//!
//! # Pipeline role
//!
//! The carrier every per-thread piece of this crate rides: the event queue, its
//! event buffer, the waiter index and the set-aside keys. Each is minted on
//! first use and released by [`Slot::clear`], which the reactor's teardown calls
//! at the end of a thread body.
//!
//! # Why not a plain `thread_local!` holding the value
//!
//! A thread-local whose value has drop glue makes the compiler emit a TLS
//! teardown callback. The ELF/PE TLS directory references it, so the linker
//! keeps it as a **root** that `--gc-sections` cannot discard, and that root
//! reaches `std`'s TLS teardown and the panic printer behind it — in every
//! binary the compiler produces, including one whose `main` is `return 0`.
//! A [`Slot`] holds a raw pointer, so it has no drop glue whatever `T` is, and
//! it is `const`-constructible: both are what make the thread-local free.
//!
//! `axle_runtime::lazy_slot` states the same reasoning and holds the same
//! shape. It is deliberately not imported: depending on the runtime as a Rust
//! crate is exactly the edge this crate exists to not have — the runtime
//! reaches the reactor by C symbol and nothing else.
//!
//! # Entry / exit invariants
//!
//! Entry: **single mutator, no reentrancy.** [`Slot::with`] hands out a
//! `&mut T` for a closure's duration; a closure that re-entered `with` on the
//! same slot would alias it. Every caller here is a top-level `extern "C"`
//! entry point, which is what makes that hold.
//!
//! Exit: the value is released only by [`Slot::clear`]. A thread that ends
//! without it leaks its queue's descriptor — which is why the runtime's thread
//! teardown calls the reactor's.

use core::cell::Cell;
use core::ptr;

/// A per-thread `T`, created on demand and released explicitly.
pub(crate) struct Slot<T> {
    /// Null until first use. `Cell<*mut T>` owns nothing, so the slot has no
    /// drop glue however large or resource-holding `T` is.
    ptr: Cell<*mut T>,
}

impl<T> Slot<T> {
    /// An empty slot. `const` so the `thread_local!` initialiser is a
    /// constant and the access compiles to a plain TLS load.
    pub(crate) const fn new() -> Self {
        Self {
            ptr: Cell::new(ptr::null_mut()),
        }
    }

    /// Run `f` against this thread's `T`, minting it with `init` on first use.
    pub(crate) fn with<R>(&self, init: impl FnOnce() -> T, f: impl FnOnce(&mut T) -> R) -> R {
        let mut current = self.ptr.get();
        if current.is_null() {
            current = Box::into_raw(Box::new(init()));
            self.ptr.set(current);
        }
        // SAFETY: non-null by the branch above, minted by `Box::into_raw` and
        // owned solely by this slot until `clear`. The single-mutator rule in
        // the module header is what makes the `&mut` unique.
        f(unsafe { &mut *current })
    }

    /// Release this thread's `T`, running its destructor. A slot that was
    /// never used holds nothing and this is a no-op.
    pub(crate) fn clear(&self) {
        let current = self.ptr.replace(ptr::null_mut());
        if !current.is_null() {
            // SAFETY: minted by `Box::into_raw` in `with`, taken out of the
            // slot just above, so nothing else can reach it.
            drop(unsafe { Box::from_raw(current) });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Slot;

    /// The value is minted once and reused, which is what makes the slot a
    /// cache rather than a factory.
    #[test]
    fn test_with_mints_once_and_reuses_the_value() {
        let slot: Slot<u32> = Slot::new();
        let mut mints = 0;
        for _ in 0..3 {
            slot.with(
                || {
                    mints += 1;
                    7
                },
                |v| assert_eq!(*v, 7),
            );
        }
        assert_eq!(mints, 1, "the initialiser ran more than once");
        slot.clear();
    }

    /// A mutation through the slot is what the next caller sees.
    #[test]
    fn test_with_hands_back_the_same_value_it_was_given() {
        let slot: Slot<u32> = Slot::new();
        slot.with(|| 0, |v| *v = 42);
        slot.with(|| 0, |v| assert_eq!(*v, 42));
        slot.clear();
    }

    /// `clear` releases, so the next `with` mints again — the property the
    /// reactor's teardown depends on when a thread is reused.
    #[test]
    fn test_clear_releases_so_the_next_use_mints_afresh() {
        let slot: Slot<u32> = Slot::new();
        slot.with(|| 1, |v| *v = 99);
        slot.clear();
        slot.with(|| 1, |v| assert_eq!(*v, 1, "a cleared slot kept its value"));
        slot.clear();
    }

    /// Clearing an untouched slot is not a fault: a thread that never armed
    /// an fd still runs the teardown.
    #[test]
    fn test_clear_on_an_unused_slot_is_a_noop() {
        let slot: Slot<u32> = Slot::new();
        slot.clear();
        slot.clear();
    }
}
