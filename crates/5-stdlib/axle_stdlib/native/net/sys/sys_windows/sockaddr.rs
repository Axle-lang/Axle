//! Encoding between the group's portable address pair and the Winsock
//! `sockaddr` family.
//!
//! # Pipeline role
//!
//! The only place in the Windows seam that knows how an address is laid out
//! in memory. Every call that hands Winsock an address gets it from
//! [`storage_of`], and every call that reads one back goes through
//! [`addr_of_storage`], so the two directions cannot disagree about a field's
//! byte order or a family's size.
//!
//! # Entry / exit invariants
//!
//! Entry: a storage read here was filled by Winsock, or zeroed by
//! [`empty_storage`]; its first field says how the rest is read.
//!
//! Exit: the encoding is total — every [`SocketAddr`] has a representation.
//! The decoding is not: a family the group does not speak answers `None`
//! rather than a misread address.

use core::ffi::c_int;
use core::mem;
use core::ptr;

use super::ffi;
use crate::native::net::addr::{IpAddr, SocketAddr};

/// A zeroed storage — the starting pattern every fill and every read uses.
pub(super) fn empty_storage() -> ffi::SockAddrStorage {
    ffi::SockAddrStorage {
        family: 0,
        rest: [0; 126],
    }
}

/// The portable pair as the `sockaddr` Winsock takes, with its length.
pub(super) fn storage_of(addr: &SocketAddr) -> (ffi::SockAddrStorage, c_int) {
    let mut storage = empty_storage();
    let len = match addr.ip {
        IpAddr::V4(octets) => {
            let sin = ffi::SockAddrIn {
                family: ffi::AF_INET as u16,
                port: addr.port.to_be(),
                address: octets,
                zero: [0; 8],
            };
            // SAFETY: `SockAddrIn` is plain data and smaller than the
            // storage, which is aligned at least as strictly.
            unsafe {
                ptr::copy_nonoverlapping(
                    ptr::addr_of!(sin).cast::<u8>(),
                    ptr::addr_of_mut!(storage).cast::<u8>(),
                    mem::size_of::<ffi::SockAddrIn>(),
                );
            }
            mem::size_of::<ffi::SockAddrIn>()
        }
        IpAddr::V6(octets) => {
            let sin6 = ffi::SockAddrIn6 {
                family: ffi::AF_INET6 as u16,
                port: addr.port.to_be(),
                flow_info: 0,
                address: octets,
                scope_id: 0,
            };
            // SAFETY: as the V4 arm.
            unsafe {
                ptr::copy_nonoverlapping(
                    ptr::addr_of!(sin6).cast::<u8>(),
                    ptr::addr_of_mut!(storage).cast::<u8>(),
                    mem::size_of::<ffi::SockAddrIn6>(),
                );
            }
            mem::size_of::<ffi::SockAddrIn6>()
        }
    };
    (storage, len as c_int)
}

/// A `sockaddr` Winsock filled, read back into the portable pair. `None` for
/// a family this group does not speak.
pub(super) fn addr_of_storage(storage: &ffi::SockAddrStorage) -> Option<SocketAddr> {
    match c_int::from(storage.family) {
        ffi::AF_INET => {
            // SAFETY: the family field says the storage holds a `SockAddrIn`,
            // which is plain data smaller than the storage.
            let sin: ffi::SockAddrIn =
                unsafe { ptr::read_unaligned(ptr::addr_of!(*storage).cast()) };
            Some(SocketAddr::new(
                IpAddr::V4(sin.address),
                u16::from_be(sin.port),
            ))
        }
        ffi::AF_INET6 => {
            // SAFETY: as the V4 arm, for `SockAddrIn6`.
            let sin6: ffi::SockAddrIn6 =
                unsafe { ptr::read_unaligned(ptr::addr_of!(*storage).cast()) };
            Some(SocketAddr::new(
                IpAddr::V6(sin6.address),
                u16::from_be(sin6.port),
            ))
        }
        _ => None,
    }
}
