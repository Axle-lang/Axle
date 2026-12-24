//! `std/dns` — the resolver-backed half of the DNS surface.
//!
//! # Pipeline role
//!
//! The three verbs here need the platform: two ask its resolver, one opens
//! a connection. The classification verbs that share the module's Axle
//! surface — `isIpv4Literal`, `isIpv6Literal`, `isLoopback` — do not, and
//! are written in Axle over `byteAt` rather than bound to a shim here.
//!
//! # Entry / exit invariants
//!
//! Entry: a host is arbitrary text a program supplied.
//!
//! Exit: every lookup goes through the one bounded resolve of
//! [`super::timeout`], and every synchronous verb waits off the carrier
//! (`super::blocking`). A failure raises `IOException` where the surface
//! declares one, and answers the falsy value where it does not — with no raise
//! left armed for an unrelated poll to find.

#![allow(clippy::not_unsafe_ptr_arg_deref)]

use core::time::Duration;

use axle_runtime::blocker::BlockingCall;
use axle_runtime::marshal::{AxleException, AxleString};
use axle_stdlib_macros::axle_native;

use super::addr::SocketAddr;
use super::blocking;
use super::refusal::{self, Refusal, Subject};
use super::sys::{Sock, SysResult};
use super::timeout;

/// The lookup of `host` and the first address it answers, `""` for none. A
/// refusal is raised as the `IOException` both forms of the verb declare.
fn first_address(
    host: String,
) -> BlockingCall<impl FnOnce() -> Lookup + Send + 'static, impl FnOnce(Option<Lookup>) -> AxleString>
{
    let asked = host.clone();
    BlockingCall {
        work: move || timeout::resolve_host_with_timeout(&asked, timeout::default_timeout()),
        finish: move |answered: Option<Lookup>| match answered {
            Some(Ok(addrs)) => addrs.first().map_or_else(AxleString::empty, |addr| {
                AxleString::from_rust(addr.ip.to_string())
            }),
            Some(Err(cause)) => {
                refusal::raise(
                    Subject::DnsResolve,
                    Refusal::Resolve {
                        host: &host,
                        cause: &cause,
                    },
                );
                AxleString::empty()
            }
            // The worker's own raise is already in flight.
            None => AxleString::empty(),
        },
    }
}

/// What the resolver answers for one name.
type Lookup = SysResult<Vec<SocketAddr>>;

#[axle_native]
fn __axle_stdlib_dns_dnsResolve(host: AxleString, _err: *mut AxleException) -> AxleString {
    first_address(host.as_str().to_string()).wait()
}

#[axle_native]
fn __axle_stdlib_dns___pollDnsResolve(host: AxleString, _err: *mut AxleException) -> i64 {
    first_address(host.as_str().to_string()).future()
}

/// Whether `host` has an address; a lookup that fails answers `false`.
fn has_an_address(
    host: String,
) -> BlockingCall<impl FnOnce() -> bool + Send + 'static, impl FnOnce(Option<bool>) -> bool> {
    let lookup = move || {
        timeout::resolve_host_with_timeout(&host, timeout::default_timeout())
            .is_ok_and(|addrs| !addrs.is_empty())
    };
    blocking::call_or(lookup, false)
}

#[axle_native]
fn __axle_stdlib_dns_dnsResolveAny(host: AxleString) -> bool {
    has_an_address(host.as_str().to_string()).wait()
}

#[axle_native]
fn __axle_stdlib_dns___pollDnsResolveAny(host: AxleString) -> i64 {
    has_an_address(host.as_str().to_string()).future()
}

/// Whether `host` accepts a connection on `port` before `timeout_ms`. A port out
/// of range has no peer, and is answered without a lookup.
fn accepts_a_connection(
    host: String,
    port: i32,
    timeout_ms: i32,
) -> BlockingCall<impl FnOnce() -> bool + Send + 'static, impl FnOnce(Option<bool>) -> bool> {
    let deadline = Duration::from_millis(u64::try_from(timeout_ms).unwrap_or(0));
    let probe = move || {
        let Ok(port) = u16::try_from(port) else {
            return false;
        };
        // The connect's own bound covers the lookup too, so a slow resolver
        // cannot extend it.
        timeout::resolve_with_timeout(&host, port, deadline).is_ok_and(|addrs| {
            addrs
                .iter()
                .any(|addr| Sock::connect_timeout(addr, deadline).is_ok())
        })
    };
    blocking::call_or(probe, false)
}

#[axle_native]
fn __axle_stdlib_dns_isReachable(host: AxleString, port: i32, timeout_ms: i32) -> bool {
    accepts_a_connection(host.as_str().to_string(), port, timeout_ms).wait()
}

#[axle_native]
fn __axle_stdlib_dns___pollIsReachable(host: AxleString, port: i32, timeout_ms: i32) -> i64 {
    accepts_a_connection(host.as_str().to_string(), port, timeout_ms).future()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(x: &str) -> AxleString {
        AxleString::from_rust(x.to_string())
    }

    #[test]
    fn test_dns_resolve_localhost_returns_a_loopback_address() {
        let mut e = AxleException;
        let r = __axle_stdlib_dns_dnsResolve(s("localhost"), &mut e);
        // localhost reliably resolves on every supported platform.
        let v = r.as_str();
        assert!(
            v == "127.0.0.1" || v == "::1",
            "unexpected localhost resolution: {:?}",
            v
        );
    }

    #[test]
    fn test_dns_resolve_any_is_false_for_a_host_no_resolver_knows() {
        assert!(__axle_stdlib_dns_dnsResolveAny(s("localhost")));
        assert!(!__axle_stdlib_dns_dnsResolveAny(s("no-such-host.invalid")));
    }

    /// A port outside the range is refused before any lookup — a probe on
    /// a port that cannot exist must not cost a resolver round trip.
    #[test]
    fn test_is_reachable_refuses_a_port_outside_the_range() {
        assert!(!__axle_stdlib_dns_isReachable(s("127.0.0.1"), 70000, 100));
        assert!(!__axle_stdlib_dns_isReachable(s("127.0.0.1"), -1, 100));
    }
}
