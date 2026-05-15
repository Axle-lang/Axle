//! `InetAddress` — host / IP pair populated by DNS lookup.
//!
//! Static-style calls (`InetAddress.getByName(host)`) synthesise a
//! zero-arg ctor receiver per the static-method-call desugaring.

#![allow(clippy::not_unsafe_ptr_arg_deref)]

use axle_runtime::marshal::AxleString;
use axle_stdlib_macros::axle_native;

use crate::native::handles;

pub struct InetAddressHandle {
    pub host: String,
    pub address: String,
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
    use std::net::ToSocketAddrs;
    let target = format!("{}:0", host.as_str());
    match target.to_socket_addrs() {
        Ok(mut iter) => match iter.next() {
            Some(sa) => handles::register(InetAddressHandle {
                host: host.as_str().to_string(),
                address: sa.ip().to_string(),
            }),
            None => 0,
        },
        Err(_) => 0,
    }
}

#[axle_native]
fn __axle_stdlib_net_InetAddress_getLocalHost(_handle: i64) -> i64 {
    let host = std::env::var("COMPUTERNAME")
        .ok()
        .or_else(|| std::env::var("HOSTNAME").ok())
        .unwrap_or_else(|| "localhost".to_string());
    use std::net::ToSocketAddrs;
    let target = format!("{}:0", host);
    match target.to_socket_addrs() {
        Ok(mut iter) => match iter.next() {
            Some(sa) => handles::register(InetAddressHandle {
                host,
                address: sa.ip().to_string(),
            }),
            None => 0,
        },
        Err(_) => 0,
    }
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
    let Some(addr) = handles::with::<InetAddressHandle, String>(handle, |a| a.address.clone())
    else {
        return false;
    };
    let timeout = std::time::Duration::from_millis(timeout_millis.max(0) as u64);
    ["7", "80", "443"].iter().any(|port| {
        let sa = format!("{}:{}", addr, port);
        sa.parse::<std::net::SocketAddr>()
            .ok()
            .map(|s| std::net::TcpStream::connect_timeout(&s, timeout).is_ok())
            .unwrap_or(false)
    })
}
