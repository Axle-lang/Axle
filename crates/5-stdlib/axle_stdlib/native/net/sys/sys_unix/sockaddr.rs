//! Encoding between the group's portable address pair and the unix
//! `sockaddr` family.
//!
//! # Pipeline role
//!
//! The only place in the unix seam that knows how an address is laid out in
//! memory. Every call that hands the kernel an address gets it from
//! [`storage_of`], and every call that reads one back goes through
//! [`addr_of_storage`], so the two directions cannot disagree about a field's
//! byte order or a family's size.
//!
//! # Entry / exit invariants
//!
//! Entry: a `sockaddr_storage` read here was filled by the kernel, or zeroed
//! by this module; its first field says how the rest is read.
//!
//! Exit: the encoding is total — every [`SocketAddr`] has a representation.
//! The decoding is not: a family the group does not speak answers `None`
//! rather than a misread address.

use core::mem;
use core::ptr;

use crate::native::net::addr::{IpAddr, SocketAddr};

/// The portable pair as the `sockaddr` the kernel takes, with its length.
pub(super) fn storage_of(addr: &SocketAddr) -> (libc::sockaddr_storage, libc::socklen_t) {
    // SAFETY: all-zero is a valid `sockaddr_storage` pattern; the family
    // field written below is what says how the rest is read.
    let mut storage: libc::sockaddr_storage = unsafe { mem::zeroed() };
    let len = match addr.ip {
        IpAddr::V4(octets) => {
            // SAFETY: zeroed is a valid `sockaddr_in`; the fields set below
            // are the ones the kernel reads. Zeroing rather than naming every
            // field is what keeps this compiling on the unixes that carry an
            // extra length byte in the struct.
            let mut sin: libc::sockaddr_in = unsafe { mem::zeroed() };
            sin.sin_family = libc::AF_INET as libc::sa_family_t;
            sin.sin_port = addr.port.to_be();
            sin.sin_addr = libc::in_addr {
                s_addr: u32::from_ne_bytes(octets),
            };
            // SAFETY: `sockaddr_in` is plain data and no larger than the
            // storage, which is aligned at least as strictly.
            unsafe {
                ptr::copy_nonoverlapping(
                    ptr::addr_of!(sin).cast::<u8>(),
                    ptr::addr_of_mut!(storage).cast::<u8>(),
                    mem::size_of::<libc::sockaddr_in>(),
                );
            }
            mem::size_of::<libc::sockaddr_in>()
        }
        IpAddr::V6(octets) => {
            // SAFETY: as the V4 arm.
            let mut sin6: libc::sockaddr_in6 = unsafe { mem::zeroed() };
            sin6.sin6_family = libc::AF_INET6 as libc::sa_family_t;
            sin6.sin6_port = addr.port.to_be();
            sin6.sin6_addr = libc::in6_addr { s6_addr: octets };
            // SAFETY: as the V4 arm.
            unsafe {
                ptr::copy_nonoverlapping(
                    ptr::addr_of!(sin6).cast::<u8>(),
                    ptr::addr_of_mut!(storage).cast::<u8>(),
                    mem::size_of::<libc::sockaddr_in6>(),
                );
            }
            mem::size_of::<libc::sockaddr_in6>()
        }
    };
    (storage, len as libc::socklen_t)
}

/// A `sockaddr` the kernel filled, read back into the portable pair. `None`
/// for a family this group does not speak.
pub(super) fn addr_of_storage(storage: &libc::sockaddr_storage) -> Option<SocketAddr> {
    match libc::c_int::from(storage.ss_family) {
        libc::AF_INET => {
            // SAFETY: the family field says the storage holds a
            // `sockaddr_in`, which is plain data no larger than the storage.
            let sin: libc::sockaddr_in =
                unsafe { ptr::read_unaligned(ptr::addr_of!(*storage).cast()) };
            Some(SocketAddr::new(
                IpAddr::V4(sin.sin_addr.s_addr.to_ne_bytes()),
                u16::from_be(sin.sin_port),
            ))
        }
        libc::AF_INET6 => {
            // SAFETY: as the V4 arm, for `sockaddr_in6`.
            let sin6: libc::sockaddr_in6 =
                unsafe { ptr::read_unaligned(ptr::addr_of!(*storage).cast()) };
            Some(SocketAddr::new(
                IpAddr::V6(sin6.sin6_addr.s6_addr),
                u16::from_be(sin6.sin6_port),
            ))
        }
        _ => None,
    }
}
