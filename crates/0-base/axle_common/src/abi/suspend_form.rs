//! What each parking native of the standard library becomes inside a state
//! machine: the twin a resume can wait through.
//!
//! A `@wait(parks)` native blocks the stack it runs on until something releases
//! it. A machine has no stack to block, so it can wait on such a call only
//! through another door that answers "ready" or "yield". This table is the one
//! list of those doors. The frame form reads it: a call to a native it lists
//! keeps its caller eligible for a machine, a call to any other makes the caller
//! keep a stack.
//!
//! Keyed by the native's HIR name (`sleep`, `Semaphore.acquire`). Only the
//! stdlib may write `@wait`, so the key cannot name a program's own function.
//! A test in `axle_sema_facts` holds the table to the stdlib: every parking
//! native has a row, every row names one, and every twin exists with the
//! native's parameters and a `Future` of its result.

/// One parking native and the function a machine awaits in its place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParkingNative {
    /// The native's HIR name: a free function's name, or `Class.member`.
    pub name: &'static str,
    /// The HIR name of its twin: called with the same arguments, it returns a
    /// `Future` of the native's result.
    pub twin: &'static str,
}

/// Every parking native of the standard library.
pub const PARKING_NATIVES: &[ParkingNative] = &[
    ParkingNative {
        name: "sleep",
        twin: "__timer",
    },
    ParkingNative {
        name: "Thread.join",
        twin: "Thread.__pollJoin",
    },
    ParkingNative {
        name: "ReentrantLock.lock",
        twin: "ReentrantLock.__pollLock",
    },
    ParkingNative {
        name: "UnboundedChannel.receive",
        twin: "UnboundedChannel.__pollReceive",
    },
    ParkingNative {
        name: "BoundedChannel.send",
        twin: "BoundedChannel.__pollSend",
    },
    ParkingNative {
        name: "BoundedChannel.receive",
        twin: "BoundedChannel.__pollReceive",
    },
    ParkingNative {
        name: "CountDownLatch.waitFor",
        twin: "CountDownLatch.__pollWaitFor",
    },
    ParkingNative {
        name: "CountDownLatch.waitForMillis",
        twin: "CountDownLatch.__pollWaitForMillis",
    },
    ParkingNative {
        name: "ReadWriteLock.readLock",
        twin: "ReadWriteLock.__pollReadLock",
    },
    ParkingNative {
        name: "ReadWriteLock.writeLock",
        twin: "ReadWriteLock.__pollWriteLock",
    },
    ParkingNative {
        name: "Semaphore.acquire",
        twin: "Semaphore.__pollAcquire",
    },
    ParkingNative {
        name: "dnsResolve",
        twin: "__pollDnsResolve",
    },
    ParkingNative {
        name: "dnsResolveAny",
        twin: "__pollDnsResolveAny",
    },
    ParkingNative {
        name: "isReachable",
        twin: "__pollIsReachable",
    },
    ParkingNative {
        name: "streamReadInto",
        twin: "__pollStreamReadInto",
    },
    ParkingNative {
        name: "streamWriteFrom",
        twin: "__pollStreamWriteFrom",
    },
    ParkingNative {
        name: "Socket.connect",
        twin: "Socket.__pollConnect",
    },
    ParkingNative {
        name: "Socket.connectWithin",
        twin: "Socket.__pollConnectWithin",
    },
    ParkingNative {
        name: "Socket.read",
        twin: "Socket.__pollRead",
    },
    ParkingNative {
        name: "Socket.write",
        twin: "Socket.__pollWrite",
    },
    ParkingNative {
        name: "ServerSocket.accept",
        twin: "ServerSocket.__pollAccept",
    },
    ParkingNative {
        name: "InetAddress.getByName",
        twin: "InetAddress.__pollGetByName",
    },
    ParkingNative {
        name: "InetAddress.isReachable",
        twin: "InetAddress.__pollIsReachable",
    },
    ParkingNative {
        name: "Process.waitFor",
        twin: "Process.__pollWaitFor",
    },
    ParkingNative {
        name: "__stdioReadByte",
        twin: "__pollStdioReadByte",
    },
    ParkingNative {
        name: "__stdioRead",
        twin: "__pollStdioRead",
    },
    ParkingNative {
        name: "__stdioReadLine",
        twin: "__pollStdioReadLine",
    },
    ParkingNative {
        name: "__stdioWrite",
        twin: "__pollStdioWrite",
    },
    ParkingNative {
        name: "__stdioWriteText",
        twin: "__pollStdioWriteText",
    },
    ParkingNative {
        name: "__stdioFlush",
        twin: "__pollStdioFlush",
    },
];

/// The twin a machine awaits in place of the parking native `name`, `None` for a
/// name the table does not hold — whose caller then keeps a stack.
pub fn twin_of(name: &str) -> Option<&'static str> {
    PARKING_NATIVES
        .iter()
        .find(|native| native.name == name)
        .map(|native| native.twin)
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::{twin_of, PARKING_NATIVES};

    #[test]
    fn test_parking_natives_no_name_is_listed_twice() {
        let names: HashSet<&str> = PARKING_NATIVES.iter().map(|n| n.name).collect();
        assert_eq!(names.len(), PARKING_NATIVES.len());
    }

    #[test]
    fn test_twin_of_sleep_is_the_timer() {
        assert_eq!(twin_of("sleep"), Some("__timer"));
    }

    #[test]
    fn test_twin_of_an_unknown_name_is_none() {
        assert_eq!(twin_of("println"), None);
    }
}
