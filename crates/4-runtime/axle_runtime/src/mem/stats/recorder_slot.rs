//! The one-load hook slot the diagnostic doors share.
//!
//! Entry: a door the runtime's hot path crosses ([`crate::module_release`],
//! [`crate::shared_block_trace`]) asks its slot to report an event, and a
//! measured or profiled build installs the recorder on first use. Exit: an
//! ordinary build installs nothing, so the door costs it one relaxed load and
//! names no counter, tracker or lock, which is what keeps those out of an
//! unmeasured link.
//!
//! The hook is a fn pointer behind an `AtomicPtr`, not a `OnceLock`: every
//! compiled program links these doors, and a `OnceLock` names `std`'s `Once`
//! with its poisoning path and the panic printer behind it, the edge
//! `alloc_track` keeps out of the same link for the same reason.

use core::marker::PhantomData;
use core::sync::atomic::{AtomicPtr, Ordering};
use core::{mem, ptr};

/// Where a recorder of `Event`s lives: null until a measured build installs one.
///
/// Every access is `Relaxed`: the pointer names code, which is immutable, so
/// no write needs publishing with it, and the recorder reaches the counters
/// through their own atomics and locks.
pub(crate) struct RecorderSlot<Event> {
    installed: AtomicPtr<()>,
    event: PhantomData<fn(Event)>,
}

impl<Event> RecorderSlot<Event> {
    /// A slot nothing has been installed in.
    pub(crate) const fn empty() -> Self {
        Self {
            installed: AtomicPtr::new(ptr::null_mut()),
            event: PhantomData,
        }
    }

    /// Install `recorder` unless one is installed already.
    ///
    /// Called on the allocation path, so after the first call it only loads:
    /// a store on every allocation would write one shared cache line from every
    /// thread of the measured program. Two threads racing the first call both
    /// store the same pointer.
    pub(crate) fn install(&self, recorder: fn(Event)) {
        // The round trip `record` relies on: a fn pointer stored as a data
        // pointer and read back unchanged needs the two to be the same width,
        // and every target the runtime ships for shares one address space for
        // code and data, so the representation is the same too.
        const {
            assert!(mem::size_of::<fn(Event)>() == mem::size_of::<*mut ()>());
        }
        if self.installed.load(Ordering::Relaxed).is_null() {
            self.installed
                .store((recorder as *const ()).cast_mut(), Ordering::Relaxed);
        }
    }

    /// Tell the recorder of `event`, when one is installed.
    pub(crate) fn record(&self, event: Event) {
        let installed = self.installed.load(Ordering::Relaxed);
        if installed.is_null() {
            return;
        }
        // SAFETY: `installed` is private and only `install` writes it, with a
        // `fn(Event)` cast to `*const ()`; the slot never holds any other
        // non-null value. The `const` assertion in `install` pins the two
        // pointer widths equal, so the transmute reads back the very fn
        // pointer stored.
        let recorder = unsafe { mem::transmute::<*mut (), fn(Event)>(installed) };
        recorder(event);
    }

    /// Empty the slot again, so a test can run both the unmeasured and the
    /// measured path of a door that lives in a `static`.
    #[cfg(test)]
    pub(crate) fn uninstall(&self) {
        self.installed.store(ptr::null_mut(), Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use core::sync::atomic::AtomicUsize;

    use super::*;

    static HEARD_BY_INSTALLED: AtomicUsize = AtomicUsize::new(0);
    static HEARD_BY_FIRST: AtomicUsize = AtomicUsize::new(0);

    fn count_event(_event: u8) {
        HEARD_BY_INSTALLED.fetch_add(1, Ordering::Relaxed);
    }

    fn count_first_event(_event: u8) {
        HEARD_BY_FIRST.fetch_add(1, Ordering::Relaxed);
    }

    fn ignore_event(_event: u8) {}

    /// An empty slot records nothing: the unmeasured path ends at the load, and
    /// calling through the null it holds would crash.
    #[test]
    fn test_record_with_no_recorder_installed_is_silent() {
        let slot = RecorderSlot::<u8>::empty();
        slot.record(0);
        assert!(slot.installed.load(Ordering::Relaxed).is_null());
    }

    /// An installed recorder hears each event once.
    #[test]
    fn test_record_with_a_recorder_installed_reaches_it_once() {
        let slot = RecorderSlot::<u8>::empty();
        slot.install(count_event);
        slot.record(0);
        assert_eq!(HEARD_BY_INSTALLED.load(Ordering::Relaxed), 1);
    }

    /// A second install leaves the first recorder in place: after the first
    /// call the allocation path only reads the slot.
    #[test]
    fn test_install_keeps_the_first_recorder() {
        let slot = RecorderSlot::<u8>::empty();
        slot.install(count_first_event);
        slot.install(ignore_event);
        slot.record(0);
        assert_eq!(HEARD_BY_FIRST.load(Ordering::Relaxed), 1);
    }
}
