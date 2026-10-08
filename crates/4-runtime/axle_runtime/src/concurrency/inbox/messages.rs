//! What a peer posts on a carrier's inbox besides a bare handle, and what
//! becomes of one nobody settles.
//!
//! The inbox declares the messages it carries, so a module that posts or takes
//! one names the inbox and the inbox names none of them back: a loan's
//! settlement ([`crate::loan`]) reads this type, it does not define it.

use crate::exception::StashedException;
use crate::task::tcb::ResultRelease;

use super::mailbox::CarrierInbox;

/// Something a borrowing carrier owes a task's owner.
///
/// One variant, and it is not a placeholder: a task that *parks* while borrowed
/// owes its owner nothing, because its block stays on the carrier that parked
/// it — see [`crate::settle`] — and only the result comes home.
pub(crate) enum Loan {
    /// The task returned. `result` is its widened value and `exception` is the
    /// throw it left armed on the borrower's thread, captured there because
    /// that thread's slot dies before the owner can read it. `release` is how
    /// the result is freed if the owner's handle was abandoned meanwhile —
    /// carried because the block it was stamped on stays with the borrower.
    Completed {
        handle: i64,
        result: i64,
        exception: Option<StashedException>,
        release: ResultRelease,
    },
}

impl Loan {
    /// The handle whose row this loan settles.
    pub(crate) fn handle(&self) -> i64 {
        match self {
            Loan::Completed { handle, .. } => *handle,
        }
    }

    /// Release a loan no table will file: the owner's row went with its table,
    /// so nobody awaits the result, and a raise it captured is freed here as
    /// that capture's last owner.
    pub(crate) fn discard(self) {
        #[cfg(test)]
        DISCARDED.with(|count| count.set(count.get() + 1));
        match self {
            Loan::Completed { exception, .. } => {
                if let Some(exception) = exception {
                    // SAFETY: a loan being discarded is off every queue and no
                    // row holds it, so no consume will re-stash the capture.
                    unsafe { exception.discard() };
                }
            }
        }
    }
}

impl Drop for CarrierInbox {
    /// The loans still queued when the last share goes are discarded, not
    /// forgotten: each may carry a capture only its discard frees.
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
    use std::sync::Arc;

    use super::*;

    /// A loan posted after the thread's own drain — by a peer still holding a
    /// share of the inbox — is discarded when the last share goes, rather than
    /// dropped with the queue and its capture never freed.
    #[test]
    fn test_a_loan_left_on_the_inbox_is_discarded_with_it() {
        let before = DISCARDED.with(core::cell::Cell::get);
        let inbox = Arc::new(CarrierInbox::new());
        let peer = Arc::clone(&inbox);
        drop(inbox);
        peer.post_loan(Loan::Completed {
            handle: 1,
            result: 0,
            exception: None,
            release: ResultRelease::NONE,
        });
        drop(peer);
        assert_eq!(
            DISCARDED.with(core::cell::Cell::get),
            before + 1,
            "the late loan went with the inbox undiscarded"
        );
    }
}
