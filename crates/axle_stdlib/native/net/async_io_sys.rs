//! The async-IO platform seam — the ONE module that touches OS
//! specifics for the socket futures: raw handle extraction
//! (`AsRawFd` / `AsRawSocket`) and the connect bootstrap. Two `cfg`
//! variants with an identical surface; everything in
//! [`super::async_io`] is shared verbatim.

#[cfg(unix)]
mod imp {
    //! unix: raw fds + a libc non-blocking `connect(2)` bootstrap;
    //! the in-flight connect is a reactor future watched writable.

    use std::io::ErrorKind;
    use std::net::{SocketAddr, TcpListener, TcpStream};
    use std::os::fd::{AsRawFd, FromRawFd};

    use axle_runtime::coro::{register_io_eager, IoPollable, PollInterest, RawSocketHandle};
    use axle_runtime::marshal::AxleException;

    pub(in crate::native::net) fn stream_handle(s: &TcpStream) -> RawSocketHandle {
        s.as_raw_fd()
    }

    pub(in crate::native::net) fn listener_handle(l: &TcpListener) -> RawSocketHandle {
        l.as_raw_fd()
    }

    /// Initiate the connect and register the reactor future.
    pub(in crate::native::net) fn register_connect(socket_handle: i64, addr: SocketAddr) -> i64 {
        match start_nonblocking_connect(addr) {
            Ok(pending) => register_io_eager(Box::new(ConnectOp {
                socket_handle,
                pending: Some(pending),
            })),
            Err(e) => {
                AxleException::io_exception(&format!("connect {}: {}", addr, e));
                0
            }
        }
    }

    /// In-flight non-blocking connect: watched writable, then
    /// `SO_ERROR` / `peer_addr` decide the outcome.
    struct ConnectOp {
        socket_handle: i64,
        pending: Option<TcpStream>,
    }

    impl IoPollable for ConnectOp {
        fn interest(&self) -> PollInterest {
            PollInterest {
                socket: self.pending.as_ref().map(|s| s.as_raw_fd()).unwrap_or(0),
                write: true,
            }
        }

        fn try_complete(&mut self) -> Option<i64> {
            let stream = self.pending.as_ref()?;
            match stream.take_error() {
                Ok(None) => {}
                Ok(Some(e)) | Err(e) => {
                    AxleException::io_exception(&format!("connectAsync: {}", e));
                    self.pending = None;
                    return Some(0);
                }
            }
            // Writability == the handshake finished (`peer_addr`
            // succeeds) — or it is still in flight (NotConnected).
            match stream.peer_addr() {
                Ok(_) => {
                    let stream = self.pending.take()?;
                    if !crate::native::net::async_io::install_connected_stream(
                        self.socket_handle,
                        stream,
                    ) {
                        AxleException::io_exception("connectAsync: socket handle vanished");
                    }
                    Some(0)
                }
                Err(e) if e.kind() == ErrorKind::NotConnected => None,
                Err(e) => {
                    AxleException::io_exception(&format!("connectAsync: {}", e));
                    self.pending = None;
                    Some(0)
                }
            }
        }
    }

    /// `socket(2)` + `SOCK_NONBLOCK` + `connect(2)`; EINPROGRESS is
    /// the expected pending state.
    fn start_nonblocking_connect(addr: SocketAddr) -> std::io::Result<TcpStream> {
        let (domain, sockaddr, len) = sockaddr_of(addr);
        // SAFETY: plain socket(2) — fd ownership transfers to the
        // TcpStream below (or is closed on the error path).
        let fd = unsafe { libc::socket(domain, libc::SOCK_STREAM | libc::SOCK_NONBLOCK, 0) };
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: `sockaddr` is a properly initialised storage of
        // `len` bytes for the matching domain.
        let rc = unsafe { libc::connect(fd, &sockaddr as *const _ as *const libc::sockaddr, len) };
        if rc != 0 {
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() != Some(libc::EINPROGRESS) {
                // SAFETY: fd came from socket(2) above, not yet handed off.
                unsafe { libc::close(fd) };
                return Err(err);
            }
        }
        // SAFETY: exclusive ownership of a valid socket fd.
        Ok(unsafe { TcpStream::from_raw_fd(fd) })
    }

    /// Encode `addr` as a `sockaddr_storage` + the domain/len pair
    /// `connect(2)` wants.
    fn sockaddr_of(addr: SocketAddr) -> (libc::c_int, libc::sockaddr_storage, libc::socklen_t) {
        // SAFETY: all-zero is a valid sockaddr_storage pattern.
        let mut storage: libc::sockaddr_storage = unsafe { std::mem::zeroed() };

        /// Copy a concrete sockaddr into the zeroed storage.
        ///
        /// SAFETY (caller): `$sin` must be a sockaddr type no larger
        /// than `sockaddr_storage`.
        macro_rules! fill {
            ($sin:expr) => {{
                let sin = $sin;
                // SAFETY: both sockaddr_in and sockaddr_in6 fit
                // inside sockaddr_storage.
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        &sin as *const _ as *const u8,
                        &mut storage as *mut _ as *mut u8,
                        std::mem::size_of_val(&sin),
                    );
                }
                std::mem::size_of_val(&sin) as libc::socklen_t
            }};
        }

        match addr {
            SocketAddr::V4(v4) => {
                let len = fill!(libc::sockaddr_in {
                    sin_family: libc::AF_INET as libc::sa_family_t,
                    sin_port: v4.port().to_be(),
                    sin_addr: libc::in_addr {
                        s_addr: u32::from_ne_bytes(v4.ip().octets()),
                    },
                    sin_zero: [0; 8],
                });
                (libc::AF_INET, storage, len)
            }
            SocketAddr::V6(v6) => {
                let len = fill!(libc::sockaddr_in6 {
                    sin6_family: libc::AF_INET6 as libc::sa_family_t,
                    sin6_port: v6.port().to_be(),
                    sin6_flowinfo: v6.flowinfo(),
                    sin6_addr: libc::in6_addr {
                        s6_addr: v6.ip().octets(),
                    },
                    sin6_scope_id: v6.scope_id(),
                });
                (libc::AF_INET6, storage, len)
            }
        }
    }
}

#[cfg(not(unix))]
mod imp {
    //! Non-unix: initiating a non-blocking `connect(2)` needs
    //! dependencies the workspace doesn't carry, so `connectAsync`
    //! runs a bounded blocking connect on an offload worker —
    //! identical future semantics, the event loop is never blocked.
    //! Accept / read / write stay readiness-driven through the
    //! portable `set_nonblocking` protocol; the park ticks instead
    //! of `poll(2)`ing (see the runtime scheduler).

    use std::net::{SocketAddr, TcpListener, TcpStream};
    use std::os::windows::io::AsRawSocket;

    use axle_runtime::coro::{register_offload, OffloadOutcome, RawSocketHandle};

    pub(in crate::native::net) fn stream_handle(s: &TcpStream) -> RawSocketHandle {
        s.as_raw_socket() as RawSocketHandle
    }

    pub(in crate::native::net) fn listener_handle(l: &TcpListener) -> RawSocketHandle {
        l.as_raw_socket() as RawSocketHandle
    }

    /// Offload-based connect: bounded blocking connect on a worker,
    /// stream installed at completion.
    pub(in crate::native::net) fn register_connect(socket_handle: i64, addr: SocketAddr) -> i64 {
        register_offload(move || {
            let timeout = crate::native::net::timeout::default_timeout();
            match TcpStream::connect_timeout(&addr, timeout) {
                Ok(stream) => {
                    if crate::native::net::async_io::install_connected_stream(socket_handle, stream)
                    {
                        OffloadOutcome::ok(0)
                    } else {
                        OffloadOutcome::err(
                            axle_common::lang::exception_name::IO_EXCEPTION,
                            "connectAsync: socket handle vanished".into(),
                        )
                    }
                }
                Err(e) => OffloadOutcome::err(
                    axle_common::lang::exception_name::IO_EXCEPTION,
                    format!("connectAsync {}: {}", addr, e),
                ),
            }
        })
    }
}

pub(in crate::native::net) use imp::{listener_handle, register_connect, stream_handle};
