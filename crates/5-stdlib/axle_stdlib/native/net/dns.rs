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

use axle_common::lang::exception_name as exception_class_name;

use axle_runtime::coro::{register_offload, OffloadOutcome};
use axle_runtime::marshal::{AxleException, AxleString};
use axle_stdlib_macros::axle_native;

use super::blocking;
use super::refusal::{self, Refusal, Subject};
use super::sys::Sock;
use super::timeout;

/// The highest port a reachability probe accepts. A number outside the
/// range is refused before any lookup: a probe on a port that cannot exist
/// must not cost a resolver round trip.
const MAX_PORT: i32 = 65535;

#[axle_native]
fn __axle_stdlib_dns_dnsResolve(host: AxleString, _err: *mut AxleException) -> AxleString {
    let lookup = host.as_str().to_string();
    let resolved = blocking::offload(move || {
        timeout::resolve_host_with_timeout(&lookup, timeout::default_timeout())
    });
    // The worker's own raise is already in flight, and the surface declares
    // `IOException`, so the caller's poll is where it lands.
    let Ok(resolved) = resolved else {
        return AxleString::empty();
    };
    match resolved {
        Ok(addrs) => match addrs.first() {
            Some(addr) => AxleString::from_rust(addr.ip.to_string()),
            None => AxleString::empty(),
        },
        Err(e) => {
            // `_err` is unused — codegen omits the out-param; propagation
            // flows through AxleException::raise → axle_native_throw.
            refusal::raise(
                Subject::DnsResolve,
                Refusal::Resolve {
                    host: host.as_str(),
                    cause: &e,
                },
            );
            AxleString::empty()
        }
    }
}

/// `dnsResolveAsync(host) : Future<string>` — the lookup runs on a
/// worker thread; the future resolves to the first IP ("" on no
/// result). Errors raise at the await.
///
/// Held to the same deadline as the synchronous verbs: a future that waits on
/// a resolver that never answers is a future nothing settles.
#[axle_native]
fn __axle_stdlib_dns_dnsResolveAsync(host: AxleString, _err: *mut AxleException) -> i64 {
    let host = host.as_str().to_string();
    let deadline = timeout::default_timeout();
    register_offload(
        move || match timeout::resolve_host_with_timeout(&host, deadline) {
            Ok(addrs) => {
                let first = addrs
                    .first()
                    .map(|a| a.ip.to_string())
                    .unwrap_or_else(String::new);
                // `ok_string`: an expired `.timeout(ms)` cancels rather than
                // awaits, so the outcome must know how to free its buffer.
                OffloadOutcome::ok_string(AxleString::from_rust(first).into_raw_i64())
            }
            Err(e) => OffloadOutcome::err(
                exception_class_name::IO_EXCEPTION,
                refusal::message(
                    Subject::DnsResolveAsync,
                    Refusal::Resolve {
                        host: &host,
                        cause: &e,
                    },
                ),
            ),
        },
    )
}

#[axle_native]
fn __axle_stdlib_dns_dnsResolveAny(host: AxleString) -> bool {
    let lookup = host.as_str().to_string();
    blocking::offload_or(
        move || {
            timeout::resolve_host_with_timeout(&lookup, timeout::default_timeout())
                .map(|addrs| !addrs.is_empty())
                .unwrap_or(false)
        },
        false,
    )
}

#[axle_native]
fn __axle_stdlib_dns_isReachable(host: AxleString, port: i32, timeout_ms: i32) -> bool {
    if !(0..=MAX_PORT).contains(&port) {
        return false;
    }
    let deadline = Duration::from_millis(timeout_ms.max(0) as u64);
    let host = host.as_str().to_string();
    blocking::offload_or(
        move || {
            // Bound the resolver leg by the user-supplied connect timeout so
            // a slow DNS server cannot extend it.
            let Ok(addrs) = timeout::resolve_with_timeout(&host, port as u16, deadline) else {
                return false;
            };
            addrs
                .into_iter()
                .any(|addr| Sock::connect_timeout(&addr, deadline).is_ok())
        },
        false,
    )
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
