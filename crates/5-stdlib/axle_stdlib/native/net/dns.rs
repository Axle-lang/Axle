//! `std/dns` — DNS resolution, reachability and IP-literal predicates.

#![allow(clippy::not_unsafe_ptr_arg_deref)]

use axle_common::lang::exception_name as exception_class_name;
use axle_runtime::coro::{register_offload, OffloadOutcome};
use axle_runtime::marshal::{AxleException, AxleString};
use axle_stdlib_macros::axle_native;
use std::net::{IpAddr, TcpStream};
use std::time::Duration;

use crate::native::net::timeout;

#[axle_native]
fn __axle_stdlib_dns_dnsResolve(host: AxleString, _err: *mut AxleException) -> AxleString {
    match timeout::resolve_host_with_timeout(host.as_str(), timeout::default_timeout()) {
        Ok(addrs) => match addrs.first() {
            Some(addr) => AxleString::from_rust(addr.ip().to_string()),
            None => AxleString::empty(),
        },
        Err(e) => {
            // _err is unused — codegen omits the out-param; propagation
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
    register_offload(move || {
        use std::net::ToSocketAddrs;
        match format!("{}:0", host).to_socket_addrs() {
            Ok(mut addrs) => match addrs.next() {
                // `ok_string`, not `ok`: the buffer is owned, and a
                // `.timeout(ms)` that expires cancels this future rather than
                // awaiting it — nothing transfers then, so the outcome carries
                // how to free what it holds.
                Some(a) => OffloadOutcome::ok_string(
                    AxleString::from_rust(a.ip().to_string()).into_raw_i64(),
                ),
                None => {
                    OffloadOutcome::ok_string(AxleString::from_rust(String::new()).into_raw_i64())
                }
            },
            Err(e) => OffloadOutcome::err(
                axle_common::lang::exception_name::IO_EXCEPTION,
                format!("dnsResolveAsync({}): {}", host, e),
            ),
        }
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
    if !(0..=65535).contains(&port) {
        return false;
    }
    let target = format!("{}:{}", host.as_str(), port);
    let connect_timeout = Duration::from_millis(timeout_ms.max(0) as u64);
    // Bound the resolver leg by the user-supplied connect timeout so
    // a slow DNS server cannot extend it.
    let Ok(addrs) = timeout::resolve_with_timeout(&target, connect_timeout) else {
        return false;
    };
    addrs
        .into_iter()
        .any(|a| TcpStream::connect_timeout(&a, connect_timeout).is_ok())
}

#[axle_native]
fn __axle_stdlib_dns_isIpv4Literal(s: AxleString) -> bool {
    s.as_str().parse::<std::net::Ipv4Addr>().is_ok()
}

#[axle_native]
fn __axle_stdlib_dns_isIpv6Literal(s: AxleString) -> bool {
    s.as_str().parse::<std::net::Ipv6Addr>().is_ok()
}

#[axle_native]
fn __axle_stdlib_dns_isLoopback(host: AxleString) -> bool {
    let view = host.as_str();
    if view.eq_ignore_ascii_case("localhost") {
        return true;
    }
    match view.parse::<IpAddr>() {
        Ok(addr) => addr.is_loopback(),
        Err(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(x: &str) -> AxleString {
        AxleString::from_rust(x.to_string())
    }

    #[test]
    fn loopback_classification() {
        assert!(__axle_stdlib_dns_isLoopback(s("localhost")));
        assert!(__axle_stdlib_dns_isLoopback(s("127.0.0.1")));
        assert!(__axle_stdlib_dns_isLoopback(s("127.99.42.1")));
        assert!(__axle_stdlib_dns_isLoopback(s("::1")));
        assert!(!__axle_stdlib_dns_isLoopback(s("8.8.8.8")));
        assert!(!__axle_stdlib_dns_isLoopback(s("example.com")));
    }

    #[test]
    fn ipv4_literal_check() {
        assert!(__axle_stdlib_dns_isIpv4Literal(s("192.168.1.1")));
        assert!(__axle_stdlib_dns_isIpv4Literal(s("0.0.0.0")));
        assert!(!__axle_stdlib_dns_isIpv4Literal(s("256.0.0.1")));
        assert!(!__axle_stdlib_dns_isIpv4Literal(s("not-an-ip")));
        assert!(!__axle_stdlib_dns_isIpv4Literal(s("::1")));
    }

    #[test]
    fn ipv6_literal_check() {
        assert!(__axle_stdlib_dns_isIpv6Literal(s("::1")));
        assert!(__axle_stdlib_dns_isIpv6Literal(s("2001:db8::1")));
        assert!(!__axle_stdlib_dns_isIpv6Literal(s("192.168.1.1")));
    }

    #[test]
    fn resolve_localhost_returns_loopback() {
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
}
