//! The re-entrancy guard every tracker entry takes.
//!
//! Entry: a body that touches a tracker map. Exit: the body ran, or the call was
//! the tracker's own bookkeeping re-entering and was dropped. The maps allocate
//! when they grow, and an allocation that reaches a counting shim again would
//! take the lock its own thread already holds.

use core::cell::Cell;

thread_local! {
    /// Whether this thread is already inside a shim.
    ///
    /// `const` initialiser so the thread-local itself allocates nothing on
    /// first touch — the same hazard one level down.
    static IN_SHIM: Cell<bool> = const { Cell::new(false) };
}

/// Run `f` unless this thread is already inside a shim.
///
/// The re-entrant call is *dropped*, not queued: it is the tracker's own
/// bookkeeping allocation, which is not part of the program's memory behaviour
/// and must not be counted as if it were.
pub(crate) fn outside_shim(f: impl FnOnce()) {
    outside_shim_value(f);
}

/// [`outside_shim`] for a body that answers: a re-entrant call yields the type's
/// default.
pub(crate) fn outside_shim_value<R: Default>(f: impl FnOnce() -> R) -> R {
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

#[cfg(test)]
mod tests {
    use super::outside_shim;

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
