//! A value built on first demand and read without a lock ever after.
//!
//! Entry: [`PublishOnce::new`] is `const`, so the cell is a plain `static`.
//! Exit: [`PublishOnce::get_or_build`] hands every caller the one value however
//! many race for it, and [`PublishOnce::get`] answers that value — or `None`
//! while nothing is built — without ever building.
//!
//! The gate is a [`Mutex`] rather than a `OnceLock` for the reason the
//! [parent module](super) gives: a `Once` is an undefined `std` symbol in the
//! object carrying this crate's `extern "C"` entry points. And the gate is
//! taken only while nothing is published. The readers are hot — every spawn
//! asks for the carrier pool, every idle park probes the offload pool — and a
//! lock taken on each of those asks would serialise the threads they run on.

use core::marker::PhantomData;
use core::ptr;
use core::sync::atomic::{AtomicPtr, Ordering};

use super::mutex::Mutex;

/// A `&'static T` built once and published to every thread.
pub(crate) struct PublishOnce<T: 'static> {
    /// Held while the value is built, so two racing first callers build one.
    gate: Mutex<()>,
    /// The built value, null until then. It is `'static` and never replaced, so
    /// a non-null pointer is valid for the rest of the process.
    published: AtomicPtr<T>,
    /// Sharing the cell shares the `&'static T` it hands out, so the cell is
    /// `Sync` only when `T` is — which `AtomicPtr` alone would not require.
    _shares: PhantomData<&'static T>,
}

impl<T: 'static> PublishOnce<T> {
    /// A cell with nothing published.
    pub(crate) const fn new() -> Self {
        Self {
            gate: Mutex::new(()),
            published: AtomicPtr::new(ptr::null_mut()),
            _shares: PhantomData,
        }
    }

    /// The value if it has been built — a peek that takes no lock and never
    /// builds.
    pub(crate) fn get(&self) -> Option<&'static T> {
        let published = self.published.load(Ordering::Acquire);
        // SAFETY: a non-null value was stored by `get_or_build` from a
        // `&'static T`, with `Release`, after `build` returned it complete; it is
        // never replaced and never freed.
        unsafe { published.as_ref() }
    }

    /// The value, built by `build` on the first call.
    ///
    /// The gate spans `build` and the pointer is read again under it, so a
    /// caller that lost the race returns the winner's value rather than
    /// building a second one — a second carrier pool or offload pool would be
    /// threads parked on a queue nobody reaches.
    pub(crate) fn get_or_build(&self, build: impl FnOnce() -> &'static T) -> &'static T {
        if let Some(value) = self.get() {
            return value;
        }
        let _building = self.gate.lock();
        if let Some(value) = self.get() {
            return value;
        }
        let value = build();
        self.published
            .store(ptr::from_ref(value).cast_mut(), Ordering::Release);
        value
    }
}

#[cfg(test)]
mod tests {
    use core::sync::atomic::AtomicUsize;
    use core::time::Duration;
    use std::thread;

    use super::*;

    /// How long the gate test gives a read to come back before calling it
    /// blocked. It bounds the failing run only: a read that skips the gate
    /// returns at once.
    const GATE_DEADLINE: Duration = Duration::from_secs(5);

    fn leaked(value: u32) -> &'static u32 {
        Box::leak(Box::new(value))
    }

    /// Nothing built is nothing answered, and asking does not build.
    #[test]
    fn test_get_before_any_build_is_none() {
        let cell: PublishOnce<u32> = PublishOnce::new();
        assert!(cell.get().is_none());
        assert!(cell.get().is_none(), "a peek built the value");
    }

    /// Once published, the value is reached without the gate: the gate is held
    /// here for the whole read, so a read that took it would not come back.
    #[test]
    fn test_a_published_value_is_reached_without_taking_the_gate() {
        let cell: &'static PublishOnce<u32> = Box::leak(Box::new(PublishOnce::new()));
        let built = ptr::from_ref(cell.get_or_build(|| leaked(1))) as usize;
        let (reached_tx, reached_rx) = std::sync::mpsc::channel();
        let gate = cell.gate.lock();
        let reader = thread::spawn(move || {
            let reached = cell.get_or_build(|| leaked(2));
            let _ = reached_tx.send(ptr::from_ref(reached) as usize);
        });
        let reached = reached_rx.recv_timeout(GATE_DEADLINE).ok();
        drop(gate);
        reader
            .join()
            .expect("the reader returns once the gate is free");
        assert_eq!(
            reached,
            Some(built),
            "a read of a published value waited on the gate it is built under"
        );
        let peeked = thread::spawn(move || cell.get().map(|v| ptr::from_ref(v) as usize));
        assert_eq!(peeked.join().expect("the peek returns"), Some(built));
    }

    /// The first call builds, and a later one is handed the same value.
    #[test]
    fn test_get_or_build_builds_once() {
        let cell: PublishOnce<u32> = PublishOnce::new();
        let first = ptr::from_ref(cell.get_or_build(|| leaked(1)));
        let second = ptr::from_ref(cell.get_or_build(|| leaked(2)));
        assert_eq!(first, second, "a built value was built again");
    }

    /// Racing first callers build one value and are all handed it.
    #[test]
    fn test_racing_first_callers_build_one_value() {
        static CELL: PublishOnce<u32> = PublishOnce::new();
        static BUILDS: AtomicUsize = AtomicUsize::new(0);

        let addresses: Vec<usize> = (0..8)
            .map(|_| {
                thread::spawn(|| {
                    let built = CELL.get_or_build(|| {
                        BUILDS.fetch_add(1, Ordering::Relaxed);
                        // Wide enough that a gate released before the build
                        // lets a second caller in.
                        thread::sleep(Duration::from_millis(20));
                        leaked(7)
                    });
                    ptr::from_ref(built) as usize
                })
            })
            .collect::<Vec<_>>()
            .into_iter()
            .map(|h| h.join().expect("racing caller completes"))
            .collect();

        assert_eq!(
            BUILDS.load(Ordering::Relaxed),
            1,
            "the gate built more than one value"
        );
        assert!(
            addresses.windows(2).all(|pair| pair[0] == pair[1]),
            "racing callers were handed different values"
        );
    }
}
