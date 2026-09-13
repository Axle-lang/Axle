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
//! Exit: every lookup is bounded by a deadline (`super::timeout`), so a
//! resolver that never answers ends the call rather than the thread. A
//! failure raises `IOException` where the surface declares one, and answers
//! the falsy value where it does not.

#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::time::Duration;

use axle_common::lang::exception_name as exception_class_name;

use axle_runtime::coro::{register_offload, OffloadOutcome};
use axle_runtime::marshal::{AxleException, AxleString};
use axle_stdlib_macros::axle_native;

use super::sys::{self, Lookup, Sock};
use super::timeout;

/// The highest port a reachability probe accepts. A number outside the
/// range is refused before any lookup: a probe on a port that cannot exist
/// must not cost a resolver round trip.
const MAX_PORT: i32 = 65535;

#[axle_native]
fn __axle_stdlib_dns_dnsResolve(host: AxleString, _err: *mut AxleException) -> AxleString {
    match timeout::resolve_host_with_timeout(host.as_str(), timeout::default_timeout()) {
        Ok(addrs) => match addrs.first() {
            Some(addr) => AxleString::from_rust(addr.ip.to_string()),
            None => AxleString::empty(),
        },
        Err(e) => {
            // `_err` is unused — codegen omits the out-param; propagation
            // flows through AxleException::raise → axle_native_throw.
            AxleException::raise(
                exception_class_name::IO_EXCEPTION,
                &format!("dnsResolve({:?}): {}", host.as_str(), e),
            );
            AxleString::empty()
        }
    }
}

/// `dnsResolveAsync(host) : Future<string>` — the lookup runs on a
/// worker thread; the future resolves to the first IP ("" on no
/// result). Errors raise at the await.
#[axle_native]
fn __axle_stdlib_dns_dnsResolveAsync(host: AxleString, _err: *mut AxleException) -> i64 {
    let host = host.as_str().to_string();
    register_offload(move || match sys::resolve(&host, 0, Lookup::Resolver) {
        Ok(addrs) => {
            let first = addrs
                .first()
                .map(|a| a.ip.to_string())
                .unwrap_or_else(String::new);
            // `ok_string`, not `ok`: the buffer is owned, and a
            // `.timeout(ms)` that expires cancels this future rather than
            // awaiting it — nothing transfers then, so the outcome carries
            // how to free what it holds.
            OffloadOutcome::ok_string(AxleString::from_rust(first).into_raw_i64())
        }
        Err(e) => OffloadOutcome::err(
            exception_class_name::IO_EXCEPTION,
            format!("dnsResolveAsync({}): {}", host, e),
        ),
    })
}

#[axle_native]
fn __axle_stdlib_dns_dnsResolveAny(host: AxleString) -> bool {
    timeout::resolve_host_with_timeout(host.as_str(), timeout::default_timeout())
        .map(|addrs| !addrs.is_empty())
        .unwrap_or(false)
}

#[axle_native]
fn __axle_stdlib_dns_isReachable(host: AxleString, port: i32, timeout_ms: i32) -> bool {
    if !(0..=MAX_PORT).contains(&port) {
        return false;
    }
    let deadline = Duration::from_millis(timeout_ms.max(0) as u64);
    // Bound the resolver leg by the user-supplied connect timeout so
    // a slow DNS server cannot extend it.
    let Ok(addrs) = timeout::resolve_with_timeout(host.as_str(), port as u16, deadline) else {
        return false;
    };
    addrs
        .into_iter()
        .any(|addr| Sock::connect_timeout(&addr, deadline).is_ok())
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
