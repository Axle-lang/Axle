//! What a peer posts on a carrier's inbox besides a bare handle, and what
//! becomes of one nobody settles.
//!
//! The inbox declares the messages it carries, so a module that posts or takes
//! one names the inbox and the inbox names none of them back: a loan's
//! settlement ([`crate::loan`]) reads this type, it does not define it.

use crate::exception::StashedException;
use crate::result_drop::ResultDrop;

use super::mailbox::CarrierInbox;

/// What a borrowing carrier owes a task's owner once the task has returned.
///
/// A task that *parks* while borrowed owes nothing: its block stays on the
/// carrier that parked it — see [`crate::settle`] — and only the result comes
/// home.
pub(crate) struct Loan {
    /// The handle whose row this loan settles.
    pub(crate) handle: i64,
    /// The task's widened value.
    pub(crate) result: i64,
    /// The throw the task left armed, captured on the borrower's thread because
    /// that thread's slot dies before the owner can read it.
    pub(crate) exception: Option<StashedException>,
    /// How the result is freed if the owner's handle was abandoned meanwhile —
    /// carried because the block it was stamped on stays with the borrower.
    pub(crate) result_drop: ResultDrop,
}

impl Loan {
    /// Release a loan no table will file: the owner's row went with its table,
    /// so nobody awaits the result. The result is released under the kind the
    /// borrowed task's block stamped, and a raise it captured is freed, each
    /// here as its last owner.
    pub(crate) fn discard(self) {
        #[cfg(test)]
        DISCARDED.with(|count| count.set(count.get() + 1));
        // SAFETY: the loan is off every queue and no row holds it, so it is the
        // only holder of `result` and this is its one release.
        unsafe { self.result_drop.release(self.result) };
        if let Some(exception) = self.exception {
            // SAFETY: a loan being discarded is off every queue and no row
            // holds it, so no consume will re-stash the capture.
            unsafe { exception.discard() };
        }
    }
}

impl Drop for CarrierInbox {
    /// The loans still queued when the last share goes are discarded, not
    /// forgotten: each may carry a result and a capture only its discard frees.
    ///
    /// The thread's teardown drains the queue first
    /// ([`crate::loan::discard_unsettled`]), but a peer holding a share can
    /// still post after it. The other queues hold only handles, which own
    /// nothing.
    fn drop(&mut self) {
        self.take_loans().into_iter().for_each(Loan::discard);
    }
}

#[cfg(test)]
thread_local! {
    /// How many loans this thread discarded — the only trace a discard leaves
    /// that a test can read.
    pub(crate) static DISCARDED: core::cell::Cell<usize> = const { core::cell::Cell::new(0) };
}

// SAFETY: a `Loan` is the sole owner of everything it carries. The handle and
// the result are plain values, and the capture was taken by `capture_pending`,
// which leaves the throwing thread's slot empty — so what travels is
// ownership, not an alias of a value another thread may still read.
unsafe impl Send for Loan {}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    use super::*;

    static DESTRUCTIONS: AtomicUsize = AtomicUsize::new(0);

    extern "C" fn counting_destructor(_object: *mut u8) {
        DESTRUCTIONS.fetch_add(1, Ordering::SeqCst);
    }

    /// A late loan's owned result is released with the inbox: the destructor
    /// runs once and the allocation is freed, where a discard that only freed
    /// the capture leaked both.
    #[test]
    fn test_a_loan_left_on_the_inbox_releases_its_result() {
        const RESULT_BYTES: usize = 16;
        let before = DESTRUCTIONS.load(Ordering::SeqCst);
        let inbox = Arc::new(CarrierInbox::new());
        // SAFETY: a fresh allocation, handed to the loan as its owned result.
        let object = unsafe { libc::malloc(RESULT_BYTES) };
        inbox.post_loan(Loan {
            handle: 2,
            result: object as i64,
            exception: None,
            result_drop: ResultDrop::Owned(Some(counting_destructor)),
        });
        drop(inbox);
        assert_eq!(
            DESTRUCTIONS.load(Ordering::SeqCst),
            before + 1,
            "the late loan's result was not released with the inbox"
        );
    }

    /// A loan posted after the thread's own drain — by a peer still holding a
    /// share of the inbox — is discarded when the last share goes, rather than
    /// dropped with the queue and its capture never freed.
    #[test]
    fn test_a_loan_left_on_the_inbox_is_discarded_with_it() {
        let before = DISCARDED.with(core::cell::Cell::get);
        let inbox = Arc::new(CarrierInbox::new());
        let peer = Arc::clone(&inbox);
        drop(inbox);
        peer.post_loan(Loan {
            handle: 1,
            result: 0,
            exception: None,
            result_drop: ResultDrop::None,
        });
        drop(peer);
        assert_eq!(
            DISCARDED.with(core::cell::Cell::get),
            before + 1,
            "the late loan went with the inbox undiscarded"
        );
    }
}
