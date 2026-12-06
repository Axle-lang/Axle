//! `InetAddress` — a host name and the address it resolved to.
//!
//! # Pipeline role
//!
//! A registry handle holding the pair, produced by a resolver lookup. The
//! static-style calls (`InetAddress.getByName(host)`) synthesise a zero-arg
//! constructor receiver per the static-method-call desugaring, which is why
//! each factory takes a handle it does not read.
//!
//! # Entry / exit invariants
//!
//! Entry: a host name a program supplied, of unknown validity.
//!
//! Exit: the factories answer the `0` handle on failure rather than raising
//! — the Axle surface documents that spelling and detects it through
//! `getHostAddress() == ""`. Every lookup is bounded by the group's deadline,
//! and every lookup and probe runs off the carrier (`super::blocking`).

#![allow(clippy::not_unsafe_ptr_arg_deref)]

use core::time::Duration;

use axle_runtime::marshal::AxleString;
use axle_stdlib_macros::axle_native;

use super::blocking;
use super::sys::{self, Sock};
use super::timeout;
use crate::native::handles;

/// The ports a reachability probe tries, in order: echo, HTTP, HTTPS. A
/// host that answers on none of them is reported unreachable, which is the
/// honest answer for a TCP probe — it cannot distinguish a filtered port
/// from an absent host.
const PROBE_PORTS: [u16; 3] = [7, 80, 443];

/// Registry handle for an `InetAddress` — the resolved hostname and its
/// address as text. An empty `address` signals an unresolved host.
pub struct InetAddressHandle {
    /// The name as the caller spelled it.
    pub host: String,
    /// The first address it resolved to.
    pub address: String,
}

/// Resolve `host` and register the handle, or answer the `0` sentinel.
///
/// The lookup runs on a worker and the handle is registered here, on the
/// calling thread. The factories declare no exception, so `0` is the whole
/// answer to a worker that came back with nothing.
fn register_resolved(host: String) -> i64 {
    let lookup = host.clone();
    let resolved = blocking::offload_or(
        move || timeout::resolve_host_with_timeout(&lookup, timeout::default_timeout()).ok(),
        None,
    );
    let Some(addrs) = resolved else {
        return 0;
    };
    match addrs.first() {
        Some(addr) => handles::register(InetAddressHandle {
            host,
            address: addr.ip.to_string(),
        }),
        None => 0,
    }
}

/// Whether any of [`PROBE_PORTS`] on `address` accepts a connection within
/// `deadline` — the whole probe, free on its arguments so it can run on a
/// worker.
fn probe_reachable(address: &str, deadline: Duration) -> bool {
    PROBE_PORTS.iter().any(|port| {
        // Already numeric: the lookup is just the resolver's own parse.
        timeout::resolve_with_timeout(address, *port, deadline)
            .map(|addrs| {
                addrs
                    .into_iter()
                    .any(|addr| Sock::connect_timeout(&addr, deadline).is_ok())
            })
            .unwrap_or(false)
    })
}

#[axle_native]
fn __axle_stdlib_net_InetAddress_new() -> i64 {
    handles::register(InetAddressHandle {
        host: String::new(),
        address: String::new(),
    })
}

#[axle_native]
fn __axle_stdlib_net_InetAddress_getByName(_handle: i64, host: AxleString) -> i64 {
    register_resolved(host.as_str().to_string())
}

#[axle_native]
fn __axle_stdlib_net_InetAddress_getLocalHost(_handle: i64) -> i64 {
    // The name the machine answers a resolver with, not an environment
    // variable's claim (which says only what launched the process wrote).
    // `localhost` is the fallback, not a failure — it is still the machine
    // the caller asked about even with no published name.
    let host = sys::hostname().unwrap_or_else(|| "localhost".to_string());
    register_resolved(host)
}

#[axle_native]
fn __axle_stdlib_net_InetAddress_getHostName(handle: i64) -> AxleString {
    let out =
        handles::with::<InetAddressHandle, String>(handle, |a| a.host.clone()).unwrap_or_default();
    AxleString::from_rust(out)
}

#[axle_native]
fn __axle_stdlib_net_InetAddress_getHostAddress(handle: i64) -> AxleString {
    let out = handles::with::<InetAddressHandle, String>(handle, |a| a.address.clone())
        .unwrap_or_default();
    AxleString::from_rust(out)
}

#[axle_native]
fn __axle_stdlib_net_InetAddress_isReachable(handle: i64, timeout_millis: i32) -> bool {
    let Some(address) = handles::with::<InetAddressHandle, String>(handle, |a| a.address.clone())
    else {
        return false;
    };
    let deadline = Duration::from_millis(timeout_millis.max(0) as u64);
    blocking::offload_or(move || probe_reachable(&address, deadline), false)
}

#[axle_native]
fn __axle_stdlib_net_InetAddress___release(handle: i64) {
    handles::release::<InetAddressHandle>(handle);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A name no resolver knows produces the `0` sentinel, which is the
    /// failure spelling the Axle surface documents.
    #[test]
    fn test_get_by_name_on_an_unknown_host_answers_the_zero_handle() {
        let name = AxleString::from_rust("no-such-host.invalid".to_string());
        assert_eq!(__axle_stdlib_net_InetAddress_getByName(0, name), 0);
    }

    /// A resolvable name carries both halves of the pair back.
    #[test]
    fn test_get_by_name_on_localhost_carries_name_and_address() {
        let name = AxleString::from_rust("localhost".to_string());
        let h = __axle_stdlib_net_InetAddress_getByName(0, name);
        assert_ne!(h, 0, "localhost must resolve");
        assert_eq!(
            __axle_stdlib_net_InetAddress_getHostName(h).as_str(),
            "localhost"
        );
        let address = __axle_stdlib_net_InetAddress_getHostAddress(h);
        assert!(!address.as_str().is_empty());
        handles::release::<InetAddressHandle>(h);
    }
}
