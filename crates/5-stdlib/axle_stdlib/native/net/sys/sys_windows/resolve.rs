//! Name resolution on Windows — `getaddrinfo`, and nothing else.
//!
//! # Pipeline role
//!
//! The seam's one entry into the platform resolver. It answers the addresses
//! to try in the order the platform ranks them, so a host with both an IPv6
//! and an IPv4 address is attempted the way the system is configured to
//! prefer rather than the way this group happens to iterate.
//!
//! # Entry / exit invariants
//!
//! Entry: Winsock has been started (the caller primes it), and `host` is
//! NUL-terminated text the caller owns for the call.
//!
//! Exit: the list `getaddrinfo` allocates is freed on every path before this
//! returns, and every address in the answer was copied out of it first — the
//! answer never points into freed memory. A lookup that yields no address
//! this group can use is an error rather than an empty list, so a caller
//! cannot read "nothing to try" as "try nothing and report success".

use core::mem;
use core::ptr;
use std::ffi::CStr;

use super::{ffi, sockaddr};
use crate::native::net::addr::SocketAddr;
use crate::native::net::sys::{SysError, SysResult};

/// Room for the longest decimal port and its terminator.
const SERVICE_BYTES: usize = 6;

/// The port as a NUL-terminated decimal service string, in a buffer the
/// caller keeps alive across the lookup.
fn service_of(port: u16) -> [u8; SERVICE_BYTES] {
    let mut buf = [0u8; SERVICE_BYTES];
    for (slot, digit) in buf.iter_mut().zip(port.to_string().as_bytes()) {
        *slot = *digit;
    }
    buf
}

/// Resolve `host` and `port` into the addresses to try.
///
/// `numeric` refuses a name outright, so the call cannot reach the network —
/// the question `connectAsync` asks before deciding whether it may run on the
/// event-loop thread at all.
pub(in crate::native::net::sys) fn resolve(
    host: &CStr,
    port: u16,
    numeric: bool,
) -> SysResult<Vec<SocketAddr>> {
    let service = service_of(port);
    let hints = ffi::AddrInfoA {
        flags: if numeric {
            ffi::AI_NUMERICSERV | ffi::AI_NUMERICHOST
        } else {
            ffi::AI_NUMERICSERV
        },
        family: ffi::AF_UNSPEC,
        socket_type: ffi::SOCK_STREAM,
        protocol: 0,
        address_len: 0,
        canonical_name: ptr::null_mut(),
        address: ptr::null_mut(),
        next: ptr::null_mut(),
    };

    let mut head: *mut ffi::AddrInfoA = ptr::null_mut();
    // SAFETY: both strings are NUL-terminated and outlive the call; `head`
    // receives a list this function frees below.
    let rc = unsafe {
        ffi::getaddrinfo(
            host.as_ptr(),
            service.as_ptr().cast(),
            ptr::addr_of!(hints),
            ptr::addr_of_mut!(head),
        )
    };
    if rc != 0 {
        return Err(SysError::Lookup {
            code: rc,
            reason: lookup_reason(rc),
        });
    }

    let found = collect(head);
    // SAFETY: `head` is the list `getaddrinfo` returned and nothing above
    // still points into it — every address was copied out.
    unsafe { ffi::freeaddrinfo(head) };

    if found.is_empty() {
        return Err(SysError::Lookup {
            code: 0,
            reason: "the name resolved to no address this group can use",
        });
    }
    Ok(found)
}

/// Walk the resolver's list, copying each address out of it.
///
/// The copy is what lets the caller free the list immediately: an answer that
/// borrowed from it would outlive the allocation it points into.
fn collect(head: *mut ffi::AddrInfoA) -> Vec<SocketAddr> {
    let mut out = Vec::new();
    let mut node = head;
    while !node.is_null() {
        // SAFETY: `node` is a link of the list `getaddrinfo` built, still
        // owned by the caller and not yet freed.
        let info = unsafe { ptr::read(node) };
        if !info.address.is_null() {
            let mut storage = sockaddr::empty_storage();
            let len = info.address_len.min(mem::size_of::<ffi::SockAddrStorage>());
            // SAFETY: `address` points at `address_len` initialised bytes and
            // the copy is clamped to the destination's size.
            unsafe {
                ptr::copy_nonoverlapping(
                    info.address.cast::<u8>(),
                    ptr::addr_of_mut!(storage).cast::<u8>(),
                    len,
                );
            }
            if let Some(addr) = sockaddr::addr_of_storage(&storage) {
                out.push(addr);
            }
        }
        node = info.next;
    }
    out
}

/// What a `getaddrinfo` return code means. Winsock reports lookups in the
/// same numbering as every other socket error, so the two tables share a
/// namespace and this one covers only the resolver's own range.
fn lookup_reason(code: i32) -> &'static str {
    match code {
        ffi::WSAHOST_NOT_FOUND => "the host is not known",
        ffi::WSATRY_AGAIN => "the name server is temporarily unavailable",
        ffi::WSANO_RECOVERY => "the name server reported a permanent failure",
        ffi::WSANO_DATA => "the host has no address of the requested kind",
        ffi::WSAEINVAL => "the lookup flags are invalid",
        ffi::WSAEAFNOSUPPORT => "the address family is not supported",
        _ => "the name could not be resolved",
    }
}
