//! `std/dns` — DNS resolution + reachability + IP literal checks.

#![allow(clippy::not_unsafe_ptr_arg_deref)]

use axle_hir::stdlib_metadata::exception_class_name;
use axle_runtime::marshal::{AxleException, AxleString};
use axle_stdlib_macros::axle_native;
use std::net::{IpAddr, TcpStream, ToSocketAddrs};
use std::time::Duration;

#[axle_native]
fn __axle_stdlib_dns_dnsResolve(host: AxleString, _err: *mut AxleException) -> AxleString {
    // Append a dummy port so ToSocketAddrs treats `host` as a
    // hostname (otherwise it expects "host:port"). We discard the
    // port from the result.
    let target = format!("{}:0", host.as_str());
    match target.to_socket_addrs() {
        Ok(mut iter) => match iter.next() {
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

#[axle_native]
fn __axle_stdlib_dns_dnsResolveAny(host: AxleString) -> bool {
    let target = format!("{}:0", host.as_str());
    target
        .to_socket_addrs()
        .map(|mut it| it.next().is_some())
        .unwrap_or(false)
}

#[axle_native]
fn __axle_stdlib_dns_isReachable(host: AxleString, port: i32, timeout_ms: i32) -> bool {
    if !(0..=65535).contains(&port) {
        return false;
    }
    let target = format!("{}:{}", host.as_str(), port);
    let Ok(addrs): Result<Vec<_>, _> = target.to_socket_addrs().map(|i| i.collect()) else {
        return false;
    };
    let timeout = Duration::from_millis(timeout_ms.max(0) as u64);
    addrs
        .into_iter()
        .any(|a| TcpStream::connect_timeout(&a, timeout).is_ok())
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
