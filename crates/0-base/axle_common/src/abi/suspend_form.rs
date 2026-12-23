//! What each parking native of the standard library becomes inside a state
//! machine: the suspend form a resume can wait through, or the reason it has
//! none.
//!
//! A `@wait(parks)` native blocks the stack it runs on until something releases
//! it. A machine has no stack to block, so it can wait on such a call only
//! through another door that answers "ready" or "yield". This table is the one
//! list of those doors. The frame form reads it: a call to a native with a form
//! keeps its caller eligible for a machine, a call to one without makes the
//! caller keep a stack.
//!
//! Keyed by the native's HIR name (`sleep`, `Semaphore.acquire`). Only the
//! stdlib may write `@wait`, so the key cannot name a program's own function.
//! A test in `axle_sema_facts` holds the table to the stdlib: every parking
//! native has a row, every row names one, and every twin exists with the
//! native's parameters and a `Future` of its result.

/// What a parking native turns into inside a state machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeWait {
    /// The native has a suspend form.
    Form(SuspendForm),
    /// The native has none, for this reason.
    Lacks(MissingForm),
}

/// A door a machine can wait through in place of the parking call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SuspendForm {
    /// `await` the named stdlib function, called with the same arguments; it
    /// returns a `Future` of the native's result.
    AwaitTwin(&'static str),
}

/// Why a parking native has no suspend form.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MissingForm {
    /// The runtime primitive answers a poll a resume can call, and no stdlib
    /// door names that poll.
    PollNotExposed,
    /// The wait carries a deadline, and the primitive's poll does not.
    DeadlineNotPolled,
    /// The verb fills or drains a caller's buffer, which would have to stay
    /// pinned across the suspension.
    BufferHeldAcrossTheWait,
    /// Nothing answers this wait without blocking a thread: it runs on a
    /// thread of its own, or an offload no twin reaches.
    NoTwin,
    /// The runtime settles the handle's row through the carrier's watch, and
    /// no expression awaits that settle and then consumes the handle.
    SettleNotAwaitable,
}

/// One parking native and what a machine makes of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParkingNative {
    /// The native's HIR name: a free function's name, or `Class.member`.
    pub name: &'static str,
    /// Its suspend form, or why it has none.
    pub wait: NativeWait,
}

/// Every parking native of the standard library.
pub const PARKING_NATIVES: &[ParkingNative] = &[
    ParkingNative {
        name: "sleep",
        wait: NativeWait::Form(SuspendForm::AwaitTwin("Async.sleep")),
    },
    ParkingNative {
        name: "Thread.join",
        wait: NativeWait::Lacks(MissingForm::SettleNotAwaitable),
    },
    ParkingNative {
        name: "ReentrantLock.lock",
        wait: NativeWait::Lacks(MissingForm::PollNotExposed),
    },
    ParkingNative {
        name: "UnboundedChannel.receive",
        wait: NativeWait::Lacks(MissingForm::PollNotExposed),
    },
    ParkingNative {
        name: "BoundedChannel.send",
        wait: NativeWait::Lacks(MissingForm::PollNotExposed),
    },
    ParkingNative {
        name: "BoundedChannel.receive",
        wait: NativeWait::Lacks(MissingForm::PollNotExposed),
    },
    ParkingNative {
        name: "CountDownLatch.waitFor",
        wait: NativeWait::Lacks(MissingForm::PollNotExposed),
    },
    ParkingNative {
        name: "CountDownLatch.waitForMillis",
        wait: NativeWait::Lacks(MissingForm::DeadlineNotPolled),
    },
    ParkingNative {
        name: "ReadWriteLock.readLock",
        wait: NativeWait::Lacks(MissingForm::PollNotExposed),
    },
    ParkingNative {
        name: "ReadWriteLock.writeLock",
        wait: NativeWait::Lacks(MissingForm::PollNotExposed),
    },
    ParkingNative {
        name: "Semaphore.acquire",
        wait: NativeWait::Lacks(MissingForm::PollNotExposed),
    },
    ParkingNative {
        name: "dnsResolve",
        wait: NativeWait::Form(SuspendForm::AwaitTwin("dnsResolveAsync")),
    },
    ParkingNative {
        name: "dnsResolveAny",
        wait: NativeWait::Lacks(MissingForm::NoTwin),
    },
    ParkingNative {
        name: "isReachable",
        wait: NativeWait::Lacks(MissingForm::NoTwin),
    },
    ParkingNative {
        name: "streamReadInto",
        wait: NativeWait::Lacks(MissingForm::BufferHeldAcrossTheWait),
    },
    ParkingNative {
        name: "streamWriteFrom",
        wait: NativeWait::Lacks(MissingForm::BufferHeldAcrossTheWait),
    },
    ParkingNative {
        name: "Socket.connect",
        wait: NativeWait::Form(SuspendForm::AwaitTwin("Socket.connectAsync")),
    },
    ParkingNative {
        name: "Socket.connectWithin",
        wait: NativeWait::Lacks(MissingForm::NoTwin),
    },
    ParkingNative {
        name: "ServerSocket.accept",
        wait: NativeWait::Form(SuspendForm::AwaitTwin("ServerSocket.acceptAsync")),
    },
    ParkingNative {
        name: "InetAddress.getByName",
        wait: NativeWait::Lacks(MissingForm::NoTwin),
    },
    ParkingNative {
        name: "InetAddress.isReachable",
        wait: NativeWait::Lacks(MissingForm::NoTwin),
    },
    ParkingNative {
        name: "Process.waitFor",
        wait: NativeWait::Lacks(MissingForm::NoTwin),
    },
];

/// What a machine makes of the parking native `name`, `None` for a name the
/// table does not hold — which the caller reads as "no form", the safe way.
pub fn native_wait(name: &str) -> Option<NativeWait> {
    PARKING_NATIVES
        .iter()
        .find(|native| native.name == name)
        .map(|native| native.wait)
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::{native_wait, NativeWait, SuspendForm, PARKING_NATIVES};

    #[test]
    fn test_parking_natives_no_name_is_listed_twice() {
        let names: HashSet<&str> = PARKING_NATIVES.iter().map(|n| n.name).collect();
        assert_eq!(names.len(), PARKING_NATIVES.len());
    }

    #[test]
    fn test_native_wait_sleep_awaits_the_timer_twin() {
        assert_eq!(
            native_wait("sleep"),
            Some(NativeWait::Form(SuspendForm::AwaitTwin("Async.sleep")))
        );
    }

    #[test]
    fn test_native_wait_unknown_name_has_no_row() {
        assert_eq!(native_wait("println"), None);
    }
}
