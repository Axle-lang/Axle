//! The Winsock declarations the Windows seam is built on — types, constants
//! and entry points.
//!
//! # Pipeline role
//!
//! Data and declarations only: nothing here performs an operation, and every
//! call into these entry points is made by a sibling module that wraps it in
//! the seam's own vocabulary. Declared rather than taken from a binding crate
//! so this group names nothing outside `core` and the two system libraries.
//!
//! # Entry / exit invariants
//!
//! Entry: `WSAStartup` has run before any other entry point here is called —
//! [`super::prime`] is what establishes that, and Winsock answers
//! `WSANOTINITIALISED` to a process that skipped it.
//!
//! Exit: nothing here allocates or frees; the layouts match what the system
//! headers declare for the 64-bit ABI, which is the only one the toolchain
//! targets.

use core::ffi::{c_char, c_int, c_long, c_void};

/// Winsock's socket: an opaque kernel handle, not a small index.
pub(super) type Socket = usize;

/// What Winsock answers instead of a socket.
pub(super) const INVALID_SOCKET: Socket = usize::MAX;
/// What every `c_int`-returning Winsock call answers on failure.
pub(super) const SOCKET_ERROR: c_int = -1;

pub(super) const AF_UNSPEC: c_int = 0;
pub(super) const AF_INET: c_int = 2;
pub(super) const AF_INET6: c_int = 23;
pub(super) const SOCK_STREAM: c_int = 1;

pub(super) const SOL_SOCKET: c_int = 0xffff;
pub(super) const SO_ERROR: c_int = 0x1007;
pub(super) const SO_SNDTIMEO: c_int = 0x1005;
pub(super) const SO_RCVTIMEO: c_int = 0x1006;

pub(super) const SD_RECEIVE: c_int = 0;
pub(super) const SD_SEND: c_int = 1;
pub(super) const SD_BOTH: c_int = 2;

/// `ioctlsocket`'s "set blocking mode" command. Written through `u32` because
/// the constant has its top bit set and `c_long` is signed here.
pub(super) const FIONBIO: c_long = 0x8004_667E_u32 as c_long;

/// The socket is usable with overlapped IO, which is what the event queue
/// needs in order to watch it.
pub(super) const WSA_FLAG_OVERLAPPED: u32 = 0x01;
/// And it is not handed to a child process.
pub(super) const WSA_FLAG_NO_HANDLE_INHERIT: u32 = 0x80;

/// `SetHandleInformation`'s inheritance bit, cleared on an accepted socket —
/// `accept` copies the listener's properties but not this seam's intent.
pub(super) const HANDLE_FLAG_INHERIT: u32 = 0x01;

pub(super) const AI_NUMERICHOST: c_int = 0x0000_0004;
pub(super) const AI_NUMERICSERV: c_int = 0x0000_0008;

pub(super) const WSAEINTR: i32 = 10004;
pub(super) const WSAEACCES: i32 = 10013;
pub(super) const WSAEINVAL: i32 = 10022;
pub(super) const WSAEMFILE: i32 = 10024;
pub(super) const WSAEWOULDBLOCK: i32 = 10035;
pub(super) const WSAEINPROGRESS: i32 = 10036;
pub(super) const WSAEALREADY: i32 = 10037;
pub(super) const WSAEAFNOSUPPORT: i32 = 10047;
pub(super) const WSAEADDRINUSE: i32 = 10048;
pub(super) const WSAEADDRNOTAVAIL: i32 = 10049;
pub(super) const WSAENETUNREACH: i32 = 10051;
pub(super) const WSAECONNABORTED: i32 = 10053;
pub(super) const WSAECONNRESET: i32 = 10054;
pub(super) const WSAENOTCONN: i32 = 10057;
pub(super) const WSAESHUTDOWN: i32 = 10058;
pub(super) const WSAETIMEDOUT: i32 = 10060;
pub(super) const WSAECONNREFUSED: i32 = 10061;
pub(super) const WSAEHOSTUNREACH: i32 = 10065;
pub(super) const WSAHOST_NOT_FOUND: i32 = 11001;
pub(super) const WSATRY_AGAIN: i32 = 11002;
pub(super) const WSANO_RECOVERY: i32 = 11003;
pub(super) const WSANO_DATA: i32 = 11004;

/// Winsock 2.2, the version this seam is written against.
pub(super) const WINSOCK_VERSION: u16 = 0x0202;

/// Room for a `WSADATA` without naming its fields: nothing here reads what
/// `WSAStartup` writes, and the layout differs between the two word sizes.
pub(super) const WSADATA_BYTES: usize = 512;

/// How many sockets one [`FdSet`] carries. `select` here is only ever asked
/// about a single socket, so one is all it needs.
const FD_SETSIZE_ONE: usize = 1;

/// `select`'s socket set, sized for the one socket this seam watches.
#[repr(C)]
pub(super) struct FdSet {
    pub(super) count: u32,
    pub(super) sockets: [Socket; FD_SETSIZE_ONE],
}

/// `select`'s deadline.
#[repr(C)]
pub(super) struct TimeVal {
    pub(super) seconds: c_long,
    pub(super) microseconds: c_long,
}

/// A filled address of either family, read through its first field.
#[repr(C, align(8))]
pub(super) struct SockAddrStorage {
    pub(super) family: u16,
    pub(super) rest: [u8; 126],
}

/// An IPv4 address as the socket layer holds it.
#[repr(C)]
pub(super) struct SockAddrIn {
    pub(super) family: u16,
    pub(super) port: u16,
    pub(super) address: [u8; 4],
    pub(super) zero: [u8; 8],
}

/// An IPv6 address as the socket layer holds it.
#[repr(C)]
pub(super) struct SockAddrIn6 {
    pub(super) family: u16,
    pub(super) port: u16,
    pub(super) flow_info: u32,
    pub(super) address: [u8; 16],
    pub(super) scope_id: u32,
}

/// One link of what `getaddrinfo` answers.
///
/// Windows orders `canonical_name` before `address`, where unix does the
/// opposite — the one field-order difference between the two declarations,
/// and the reason each seam declares its own.
#[repr(C)]
pub(super) struct AddrInfoA {
    pub(super) flags: c_int,
    pub(super) family: c_int,
    pub(super) socket_type: c_int,
    pub(super) protocol: c_int,
    pub(super) address_len: usize,
    pub(super) canonical_name: *mut c_char,
    pub(super) address: *mut c_void,
    pub(super) next: *mut AddrInfoA,
}

#[link(name = "ws2_32")]
extern "system" {
    pub(super) fn WSAStartup(version: u16, data: *mut u8) -> c_int;
    pub(super) fn WSAGetLastError() -> c_int;
    pub(super) fn WSASocketW(
        family: c_int,
        socket_type: c_int,
        protocol: c_int,
        protocol_info: *mut c_void,
        group: u32,
        flags: u32,
    ) -> Socket;
    pub(super) fn closesocket(socket: Socket) -> c_int;
    pub(super) fn connect(socket: Socket, name: *const c_void, name_len: c_int) -> c_int;
    pub(super) fn bind(socket: Socket, name: *const c_void, name_len: c_int) -> c_int;
    pub(super) fn listen(socket: Socket, backlog: c_int) -> c_int;
    pub(super) fn accept(socket: Socket, address: *mut c_void, address_len: *mut c_int) -> Socket;
    pub(super) fn getsockname(socket: Socket, name: *mut c_void, name_len: *mut c_int) -> c_int;
    pub(super) fn getpeername(socket: Socket, name: *mut c_void, name_len: *mut c_int) -> c_int;
    pub(super) fn recv(socket: Socket, buf: *mut c_char, len: c_int, flags: c_int) -> c_int;
    pub(super) fn send(socket: Socket, buf: *const c_char, len: c_int, flags: c_int) -> c_int;
    pub(super) fn shutdown(socket: Socket, how: c_int) -> c_int;
    pub(super) fn ioctlsocket(socket: Socket, command: c_long, argument: *mut u32) -> c_int;
    pub(super) fn setsockopt(
        socket: Socket,
        level: c_int,
        name: c_int,
        value: *const c_char,
        value_len: c_int,
    ) -> c_int;
    pub(super) fn getsockopt(
        socket: Socket,
        level: c_int,
        name: c_int,
        value: *mut c_char,
        value_len: *mut c_int,
    ) -> c_int;
    pub(super) fn select(
        count: c_int,
        readable: *mut FdSet,
        writable: *mut FdSet,
        failed: *mut FdSet,
        timeout: *const TimeVal,
    ) -> c_int;
    pub(super) fn getaddrinfo(
        host: *const c_char,
        service: *const c_char,
        hints: *const AddrInfoA,
        result: *mut *mut AddrInfoA,
    ) -> c_int;
    pub(super) fn freeaddrinfo(head: *mut AddrInfoA);
    pub(super) fn gethostname(name: *mut c_char, name_len: c_int) -> c_int;
}

#[link(name = "kernel32")]
extern "system" {
    pub(super) fn SetHandleInformation(handle: *mut c_void, mask: u32, flags: u32) -> c_int;
}
