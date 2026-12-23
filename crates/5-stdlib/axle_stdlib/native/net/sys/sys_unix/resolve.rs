//! Name resolution on unix — `getaddrinfo`, and nothing else.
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
//! Entry: `host` is NUL-terminated text the caller owns for the call.
//!
//! Exit: the list `getaddrinfo` allocates is freed on every path before this
//! returns, and every address in the answer was copied out of it first — the
//! answer never points into freed memory. A lookup that yields no address
//! this group can use is an error rather than an empty list, so a caller
//! cannot read "nothing to try" as "try nothing and report success".

use core::ffi::CStr;
use core::{mem, ptr};

use super::sockaddr;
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
/// the question a launched `connect` asks before deciding whether it may run on the
/// event-loop thread at all.
pub(in crate::native::net::sys) fn resolve(
    host: &CStr,
    port: u16,
    numeric: bool,
) -> SysResult<Vec<SocketAddr>> {
    let service = service_of(port);
    // SAFETY: all-zero is a valid `addrinfo` pattern; the fields set below
    // are the ones `getaddrinfo` reads from hints.
    let mut hints: libc::addrinfo = unsafe { mem::zeroed() };
    hints.ai_family = libc::AF_UNSPEC;
    hints.ai_socktype = libc::SOCK_STREAM;
    hints.ai_flags = libc::AI_NUMERICSERV;
    if numeric {
        hints.ai_flags |= libc::AI_NUMERICHOST;
    }

    let mut head: *mut libc::addrinfo = ptr::null_mut();
    // SAFETY: both strings are NUL-terminated and outlive the call; `head`
    // receives a list this function frees below.
    let rc = unsafe {
        libc::getaddrinfo(
            host.as_ptr(),
            service.as_ptr().cast(),
            &hints,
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
    unsafe { libc::freeaddrinfo(head) };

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
fn collect(head: *mut libc::addrinfo) -> Vec<SocketAddr> {
    let mut out = Vec::new();
    let mut node = head;
    while !node.is_null() {
        // SAFETY: `node` is a link of the list `getaddrinfo` built, still
        // owned by the caller and not yet freed.
        let info = unsafe { ptr::read(node) };
        if !info.ai_addr.is_null() {
            // SAFETY: all-zero is a valid `sockaddr_storage` pattern.
            let mut storage: libc::sockaddr_storage = unsafe { mem::zeroed() };
            let len = (info.ai_addrlen as usize).min(mem::size_of::<libc::sockaddr_storage>());
            // SAFETY: `ai_addr` points at `ai_addrlen` initialised bytes and
            // the copy is clamped to the destination's size.
            unsafe {
                ptr::copy_nonoverlapping(
                    info.ai_addr.cast::<u8>(),
                    ptr::addr_of_mut!(storage).cast::<u8>(),
                    len,
                );
            }
            if let Some(addr) = sockaddr::addr_of_storage(&storage) {
                out.push(addr);
            }
        }
        node = info.ai_next;
    }
    out
}

/// What a `getaddrinfo` return code means. The codes travel in their own
/// error variant, never in `errno`, so a value one platform shares with an
/// `errno` cannot be misread.
fn lookup_reason(code: i32) -> &'static str {
    match code {
        libc::EAI_AGAIN => "the name server is temporarily unavailable",
        libc::EAI_BADFLAGS => "the lookup flags are invalid",
        libc::EAI_FAIL => "the name server reported a permanent failure",
        libc::EAI_FAMILY => "the address family is not supported",
        libc::EAI_MEMORY => "the resolver ran out of memory",
        libc::EAI_NONAME => "the host is not known",
        libc::EAI_SERVICE => "the service is not available for this socket type",
        libc::EAI_SOCKTYPE => "the socket type is not supported",
        libc::EAI_SYSTEM => "the resolver failed at the system level",
        _ => "the name could not be resolved",
    }
}
