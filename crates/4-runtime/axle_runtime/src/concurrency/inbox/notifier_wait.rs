//! The two parks on a [`CarrierInbox`]: a condvar wait and a wait carried by the
//! event queue's notifier.
//!
//! Entry: an inbox and a timeout. Exit: the park ended by a post, a nudge or the
//! timeout, with the nudge consumed. Both tests of emptiness share the
//! producers' lock, so a post lands before the test or after the wait releases
//! the lock, and no wake is slept through.

use core::time::Duration;

use crate::io_poller::ReactorNotifier;

use super::mailbox::CarrierInbox;

impl CarrierInbox {
    /// Whether something already arrived, consuming a nudge as [`Self::wait`]
    /// does — the look a park that does not wait on this inbox takes first, so
    /// what landed before it is not slept through.
    pub(crate) fn take_arrival(&self) -> bool {
        let mut queues = self.queues.lock();
        let arrived = queues.has_arrived();
        queues.look_again = false;
        arrived
    }

    /// Park until something arrives or `timeout` elapses. Returns at once when
    /// one already has, so an entry that landed before the park began costs
    /// nothing beyond the check.
    ///
    /// The emptiness test and the park share the producers' lock, so a push
    /// lands before the test or after the wait releases it. The test covers
    /// every queue and the nudge, or the park would sleep with work in hand.
    ///
    /// A nudge is consumed by the park it ends: the frame it was for re-tests
    /// its primitive next.
    pub(crate) fn wait(&self, timeout: Duration) {
        let mut queues = self.queues.lock();
        if !queues.has_arrived() {
            self.arrived.wait_for(&mut queues, timeout);
        }
        queues.look_again = false;
    }

    /// [`Self::wait`] for a thread whose park is `park`, a block on the event
    /// queue: the same rule, with the wake carried across the kernel instead of
    /// a condvar.
    ///
    /// The notifier is installed under the lock after the emptiness look, so a
    /// producer either stops the park or finds the notifier, and a notify sent
    /// before `park` blocks makes it return at once. It is dropped when the
    /// park ends: held across parks, it could name a replaced queue. `park`
    /// runs without the lock, which a producer needs to end it.
    pub(crate) fn park_in_reactor(&self, park: impl FnOnce()) {
        {
            let mut queues = self.queues.lock();
            if queues.has_arrived() {
                queues.look_again = false;
                return;
            }
            queues.reactor = ReactorNotifier::current();
        }
        park();
        let spent = {
            let mut queues = self.queues.lock();
            queues.look_again = false;
            queues.reactor.take()
        };
        drop(spent);
    }
}
