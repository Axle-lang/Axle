//! `Socket` (TCP client), `ServerSocket` (TCP listener),
//! `InputStream` (readable stream), and `OutputStream` (writable stream).
//!
//! `Socket` and `ServerSocket` wrap stdlib `TcpStream` / `TcpListener`
//! under `parking_lot::Mutex` at the handle registry so mutating methods
//! (`connect`, `bind`, `close`, …) can take exclusive access.
//!
//! `InputStream` and `OutputStream` each hold a cloned `Arc` of the
//! originating socket's inner `TcpStream` mutex, so all three objects
//! (`Socket`, `InputStream`, `OutputStream`) share one live `TcpStream`
//! without any outer lock contention. They are registered as plain `Box<T>`
//! handles (not `Mutex<T>`) because their only mutable state is the
//! already-`Mutex`-guarded `TcpStream`.

#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::Arc;

use axle_common::lang::exception_name as exception_class_name;
use axle_runtime::marshal::{AxleException, AxleString};
use axle_stdlib_macros::axle_native;
use parking_lot::Mutex;

use crate::native::errors::{AxleError, AxleResult};
use crate::native::handles;

pub(crate) const SOCKET_CLASS: &str = "Socket";
pub(crate) const SERVER_SOCKET_CLASS: &str = "ServerSocket";
pub(crate) const INPUT_STREAM_CLASS: &str = "InputStream";
pub(crate) const OUTPUT_STREAM_CLASS: &str = "OutputStream";

pub(crate) type LockedSocket = Mutex<Socket>;
pub(crate) type LockedServerSocket = Mutex<ServerSocket>;

// ============================================================================
// Class impls
// ============================================================================

/// TCP client socket
pub struct Socket {
    stream: Arc<Mutex<Option<TcpStream>>>,
    host: String,
    port: u16,
    connected: bool,
    /// `true` once the async path has switched the stream to
    /// non-blocking. `set_nonblocking` is idempotent but each call is a
    /// syscall (`ioctl(FIONBIO)`); the flag makes the async read/write
    /// ops issue it exactly once instead of per operation.
    nonblocking: bool,
}

impl Socket {
    /// Run `f` on the live stream, switching it non-blocking on the
    /// first call only. The async read/write ops' access path — the
    /// flag collapses one `ioctl(FIONBIO)` per operation to one per
    /// socket. `None` when not connected.
    pub(crate) fn ensure_nonblocking_then<R>(
        &mut self,
        f: impl FnOnce(&TcpStream) -> Option<R>,
    ) -> Option<R> {
        let guard = self.stream.lock();
        let stream = guard.as_ref()?;
        if !self.nonblocking {
            stream.set_nonblocking(true).ok()?;
            self.nonblocking = true;
        }
        f(stream)
    }
    /// Target host for the async connect path.
    pub(crate) fn host_for_async(&self) -> String {
        self.host.clone()
    }

    /// Target port for the async connect path.
    pub(crate) fn port_for_async(&self) -> u16 {
        self.port
    }

    /// Run `f` on the live stream (None when not connected) — the
    /// async read/write ops' access path.
    pub(crate) fn with_stream_for_async<R>(
        &self,
        f: impl FnOnce(&TcpStream) -> Option<R>,
    ) -> Option<R> {
        self.stream.lock().as_ref().and_then(f)
    }

    /// Install the stream a finished `connectAsync` produced and
    /// mark the socket connected.
    pub(crate) fn install_async_stream(&mut self, stream: TcpStream) {
        *self.stream.lock() = Some(stream);
        self.connected = true;
    }

    /// Wrap a freshly `accept`ed peer stream (async accept path).
    pub(crate) fn from_accepted(stream: TcpStream, addr: std::net::SocketAddr) -> Self {
        Self {
            stream: Arc::new(Mutex::new(Some(stream))),
            host: addr.ip().to_string(),
            port: addr.port(),
            connected: true,
            nonblocking: false,
        }
    }

    /// Create a new socket (not yet connected)
    pub fn new(host: &str, port: u16) -> Self {
        Self {
            stream: Arc::new(Mutex::new(None)),
            host: host.to_string(),
            port,
            connected: false,
            nonblocking: false,
        }
    }

    /// Clone the inner stream `Arc` so an `InputStream` or `OutputStream`
    /// can share the live `TcpStream` without copying or owning it.
    pub(crate) fn clone_stream_arc(&self) -> Arc<Mutex<Option<TcpStream>>> {
        Arc::clone(&self.stream)
    }

    /// Connect to remote host. Both DNS resolution and per-addr
    /// `connect_timeout` use the default net deadline — unbounded
    /// `TcpStream::connect` could hang on a black-hole IP.
    pub fn connect(&mut self) -> AxleResult<()> {
        let timeout = crate::native::net::timeout::default_timeout();
        let target = format!("{}:{}", self.host, self.port);
        let addrs = crate::native::net::timeout::resolve_with_timeout(&target, timeout)
            .map_err(|e| AxleError::Network(format!("resolve {}: {}", target, e)))?;
        let mut last_err: Option<std::io::Error> = None;
        for addr in addrs {
            match TcpStream::connect_timeout(&addr, timeout) {
                Ok(stream) => {
                    *self.stream.lock() = Some(stream);
                    self.connected = true;
                    return Ok(());
                }
                Err(e) => last_err = Some(e),
            }
        }
        Err(AxleError::Network(format!(
            "connect {}: {}",
            target,
            last_err
                .map(|e| e.to_string())
                .unwrap_or_else(|| "no address resolved".to_string()),
        )))
    }

    /// Get input stream for reading
    pub fn get_input_stream(&self) -> AxleResult<Vec<u8>> {
        if !self.connected {
            return Err(AxleError::Network("Socket not connected".into()));
        }
        let mut stream_guard = self.stream.lock();
        if let Some(stream) = stream_guard.as_mut() {
            let mut buf = vec![0u8; 4096];
            let n = stream.read(&mut buf)?;
            buf.truncate(n);
            Ok(buf)
        } else {
            Err(AxleError::Network("No stream available".into()))
        }
    }

    /// Get output stream for writing
    pub fn write_bytes(&self, data: &[u8]) -> AxleResult<()> {
        if !self.connected {
            return Err(AxleError::Network("Socket not connected".into()));
        }
        let mut stream_guard = self.stream.lock();
        if let Some(stream) = stream_guard.as_mut() {
            stream.write_all(data)?;
            Ok(())
        } else {
            Err(AxleError::Network("No stream available".into()))
        }
    }

    /// Check if connected
    pub fn is_connected(&self) -> bool {
        self.connected
    }

    /// Get remote host
    pub fn get_inet_address(&self) -> &str {
        &self.host
    }

    /// Get remote port
    pub fn get_port(&self) -> u16 {
        self.port
    }

    /// Close socket. `shutdown(Both)` first, so the peer observes a clean
    /// FIN even when unread data sits in the receive buffer (a bare drop
    /// would send an abortive RST in that case); then drop the single-owner
    /// `TcpStream`, which `close(2)`s the fd.
    pub fn close(&mut self) -> AxleResult<()> {
        if let Some(stream) = self.stream.lock().take() {
            let _ = stream.shutdown(Shutdown::Both);
        }
        self.connected = false;
        Ok(())
    }
}

/// TCP server socket
pub struct ServerSocket {
    listener: Option<TcpListener>,
    port: u16,
    listening: bool,
    /// `true` once the async accept path has switched the listener to
    /// non-blocking — same one-`ioctl`-per-socket gate as [`Socket`].
    nonblocking: bool,
}

impl ServerSocket {
    /// Run `f` on the live listener, switching it non-blocking on the
    /// first call only — the async accept path. `None` when not
    /// listening.
    pub(crate) fn with_listener_nonblocking<R>(
        &mut self,
        f: impl FnOnce(&TcpListener) -> Option<R>,
    ) -> Option<R> {
        let listener = self.listener.as_ref()?;
        if !self.nonblocking {
            listener.set_nonblocking(true).ok()?;
            self.nonblocking = true;
        }
        f(listener)
    }

    /// One non-blocking accept attempt. `None` = not listening;
    /// `Some(Err(WouldBlock))` = no peer yet.
    pub(crate) fn try_accept_nonblocking(
        &self,
    ) -> Option<std::io::Result<(TcpStream, std::net::SocketAddr)>> {
        Some(self.listener.as_ref()?.accept())
    }

    /// Create a new server socket
    pub fn new(port: u16) -> AxleResult<Self> {
        Ok(Self {
            listener: None,
            port,
            listening: false,
            nonblocking: false,
        })
    }

    /// Bind and start listening. Port `0` requests an ephemeral
    /// port from the OS — `self.port` is updated to the real bound
    /// port so `getLocalPort()` reports something connectable.
    pub fn bind(&mut self) -> AxleResult<()> {
        let listener = TcpListener::bind(("127.0.0.1", self.port))?;
        self.port = listener.local_addr()?.port();
        self.listener = Some(listener);
        self.listening = true;
        Ok(())
    }

    /// Accept an incoming connection (blocking)
    pub fn accept(&self) -> AxleResult<Socket> {
        let listener = self
            .listener
            .as_ref()
            .ok_or_else(|| AxleError::Network("ServerSocket not listening".to_string()))?;

        let (stream, addr) = listener.accept()?;
        Ok(Socket {
            stream: Arc::new(Mutex::new(Some(stream))),
            host: addr.ip().to_string(),
            port: addr.port(),
            connected: true,
            nonblocking: false,
        })
    }

    /// Get listening port
    pub fn get_local_port(&self) -> u16 {
        self.port
    }

    /// Close server socket
    pub fn close(&mut self) -> AxleResult<()> {
        self.listening = false;
        self.listener = None;
        Ok(())
    }
}

// ============================================================================
// InputStream — readable byte stream sharing the socket's TcpStream Arc
// ============================================================================

/// Readable byte stream created by `Socket.getInputStream()`. Shares the
/// originating socket's inner `Arc<Mutex<Option<TcpStream>>>` so reads
/// interleave correctly with the socket's own blocking operations.
pub struct InputStream {
    stream: Arc<Mutex<Option<TcpStream>>>,
}

impl InputStream {
    /// Read up to `max` bytes. Returns an empty `String` on EOF (peer
    /// closed the write side). Raises `AxleError::Network` on a real
    /// I/O error or when the stream has been cleared by `close()`.
    pub fn read(&self, max: usize) -> AxleResult<String> {
        let cap = max.clamp(1, 65536);
        let mut guard = self.stream.lock();
        match guard.as_mut() {
            Some(stream) => {
                let mut buf = vec![0u8; cap];
                match stream.read(&mut buf) {
                    Ok(n) => {
                        buf.truncate(n);
                        Ok(String::from_utf8_lossy(&buf).into_owned())
                    }
                    Err(e) => Err(AxleError::Network(e.to_string())),
                }
            }
            None => Err(AxleError::Network(
                "InputStream: stream closed or not connected".to_string(),
            )),
        }
    }
}

// ============================================================================
// OutputStream — writable byte stream sharing the socket's TcpStream Arc
// ============================================================================

/// Writable byte stream created by `Socket.getOutputStream()`. Shares the
/// originating socket's inner `Arc<Mutex<Option<TcpStream>>>`.
pub struct OutputStream {
    stream: Arc<Mutex<Option<TcpStream>>>,
}

impl OutputStream {
    /// Write all bytes of `data` to the peer, blocking until every byte
    /// has been accepted by the OS send buffer.
    pub fn write_data(&self, data: &[u8]) -> AxleResult<()> {
        let mut guard = self.stream.lock();
        match guard.as_mut() {
            Some(stream) => stream
                .write_all(data)
                .map_err(|e| AxleError::Network(e.to_string())),
            None => Err(AxleError::Network(
                "OutputStream: stream closed or not connected".to_string(),
            )),
        }
    }

    /// Flush. For `TcpStream` this propagates any pending socket error
    /// but performs no userspace buffering (the OS owns the send buffer).
    pub fn flush(&self) -> AxleResult<()> {
        let mut guard = self.stream.lock();
        match guard.as_mut() {
            Some(stream) => stream
                .flush()
                .map_err(|e| AxleError::Network(e.to_string())),
            None => Err(AxleError::Network(
                "OutputStream: stream closed or not connected".to_string(),
            )),
        }
    }
}

// ============================================================================
// FFI — Socket
// ============================================================================

#[axle_native]
fn __axle_stdlib_net_Socket_new(host: AxleString, port: i32) -> i64 {
    handles::register_locked(Socket::new(host.as_str(), port as u16))
}

#[axle_native]
fn __axle_stdlib_net_Socket_connect(handle: i64, _err: *mut AxleException) {
    handles::with_or_raise::<LockedSocket, _, _>(
        handle,
        handles::HandleRaise::io(SOCKET_CLASS),
        (),
        |s| s.lock().connect(),
    );
}

#[axle_native]
fn __axle_stdlib_net_Socket_getInputStream(handle: i64, _err: *mut AxleException) -> i64 {
    handles::with_or_raise::<LockedSocket, _, _>(
        handle,
        handles::HandleRaise::io(SOCKET_CLASS),
        0,
        |s| {
            let socket = s.lock();
            if !socket.is_connected() {
                return Err(AxleError::Network(
                    "Socket.getInputStream(): socket not connected".to_string(),
                ));
            }
            Ok(handles::register(InputStream {
                stream: socket.clone_stream_arc(),
            }))
        },
    )
}

#[axle_native]
fn __axle_stdlib_net_Socket_getOutputStream(handle: i64, _err: *mut AxleException) -> i64 {
    handles::with_or_raise::<LockedSocket, _, _>(
        handle,
        handles::HandleRaise::io(SOCKET_CLASS),
        0,
        |s| {
            let socket = s.lock();
            if !socket.is_connected() {
                return Err(AxleError::Network(
                    "Socket.getOutputStream(): socket not connected".to_string(),
                ));
            }
            Ok(handles::register(OutputStream {
                stream: socket.clone_stream_arc(),
            }))
        },
    )
}

#[axle_native]
fn __axle_stdlib_net_Socket_isConnected(handle: i64) -> bool {
    handles::with_locked::<Socket, bool>(handle, false, |s| s.is_connected())
}

#[axle_native]
fn __axle_stdlib_net_Socket_getInetAddress(handle: i64) -> AxleString {
    handles::with_string::<LockedSocket>(handle, |s| s.lock().get_inet_address().to_string())
}

#[axle_native]
fn __axle_stdlib_net_Socket_getPort(handle: i64) -> i32 {
    handles::with_locked::<Socket, i32>(handle, 0, |s| s.get_port() as i32)
}

#[axle_native]
fn __axle_stdlib_net_Socket_close(handle: i64, _err: *mut AxleException) {
    // Close even if the handle is unknown — the registry side may
    // have already dropped, that's not an error.
    let res = handles::with::<LockedSocket, AxleResult<()>>(handle, |s| s.lock().close());
    handles::release::<LockedSocket>(handle);
    if let Some(Err(e)) = res {
        AxleException::raise(exception_class_name::IO_EXCEPTION, &e.to_string());
    }
}

// ============================================================================
// FFI — InputStream
// ============================================================================

#[axle_native]
fn __axle_stdlib_net_InputStream_read(
    handle: i64,
    max: i32,
    _err: *mut AxleException,
) -> AxleString {
    let s = handles::with_or_raise::<InputStream, _, _>(
        handle,
        handles::HandleRaise::io(INPUT_STREAM_CLASS),
        String::new(),
        |inp| inp.read(max as usize),
    );
    AxleString::from_rust(s)
}

#[axle_native]
fn __axle_stdlib_net_InputStream_close(handle: i64, _err: *mut AxleException) {
    // Best-effort shutdown of the read side — inform the peer of EOF on
    // this direction without closing the write side.
    handles::with::<InputStream, ()>(handle, |inp| {
        if let Some(stream) = inp.stream.lock().as_ref() {
            let _ = stream.shutdown(Shutdown::Read);
        }
    });
    handles::release::<InputStream>(handle);
}

// ============================================================================
// FFI — OutputStream
// ============================================================================

#[axle_native]
fn __axle_stdlib_net_OutputStream_write(
    handle: i64,
    data: AxleString,
    _err: *mut AxleException,
) {
    handles::with_or_raise::<OutputStream, _, _>(
        handle,
        handles::HandleRaise::io(OUTPUT_STREAM_CLASS),
        (),
        |out| out.write_data(data.as_bytes()),
    );
}

#[axle_native]
fn __axle_stdlib_net_OutputStream_flush(handle: i64, _err: *mut AxleException) {
    handles::with_or_raise::<OutputStream, _, _>(
        handle,
        handles::HandleRaise::io(OUTPUT_STREAM_CLASS),
        (),
        |out| out.flush(),
    );
}

#[axle_native]
fn __axle_stdlib_net_OutputStream_close(handle: i64, _err: *mut AxleException) {
    // Best-effort shutdown of the write side — sends a FIN to the peer.
    handles::with::<OutputStream, ()>(handle, |out| {
        if let Some(stream) = out.stream.lock().as_ref() {
            let _ = stream.shutdown(Shutdown::Write);
        }
    });
    handles::release::<OutputStream>(handle);
}

// ============================================================================
// FFI — ServerSocket
// ============================================================================

#[axle_native]
fn __axle_stdlib_net_ServerSocket_new(port: i32, _err: *mut AxleException) -> i64 {
    match ServerSocket::new(port as u16) {
        Ok(ss) => handles::register_locked(ss),
        Err(e) => {
            AxleException::raise(exception_class_name::IO_EXCEPTION, &e.to_string());
            0
        }
    }
}

#[axle_native]
fn __axle_stdlib_net_ServerSocket_bind(handle: i64, _err: *mut AxleException) {
    handles::with_or_raise::<LockedServerSocket, _, _>(
        handle,
        handles::HandleRaise::io(SERVER_SOCKET_CLASS),
        (),
        |s| s.lock().bind(),
    );
}

#[axle_native]
fn __axle_stdlib_net_ServerSocket_accept(handle: i64, _err: *mut AxleException) -> i64 {
    handles::with_or_raise::<LockedServerSocket, _, _>(
        handle,
        handles::HandleRaise::io(SERVER_SOCKET_CLASS),
        0,
        |s| s.lock().accept().map(handles::register_locked),
    )
}

#[axle_native]
fn __axle_stdlib_net_ServerSocket_getLocalPort(handle: i64) -> i32 {
    handles::with_locked::<ServerSocket, i32>(handle, 0, |s| s.get_local_port() as i32)
}

#[axle_native]
fn __axle_stdlib_net_ServerSocket_close(handle: i64, _err: *mut AxleException) {
    let res = handles::with::<LockedServerSocket, AxleResult<()>>(handle, |s| s.lock().close());
    handles::release::<LockedServerSocket>(handle);
    if let Some(Err(e)) = res {
        AxleException::raise(exception_class_name::IO_EXCEPTION, &e.to_string());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ptr;

    #[test]
    fn test_socket_new_records_host_and_port() {
        let s = Socket::new("localhost", 8080);
        assert_eq!(s.get_inet_address(), "localhost");
        assert_eq!(s.get_port(), 8080);
    }

    #[test]
    fn test_socket_not_connected_on_creation() {
        let s = Socket::new("127.0.0.1", 1234);
        assert!(!s.is_connected());
    }

    #[test]
    fn test_server_socket_creation_records_port() {
        let server = ServerSocket::new(9090).expect("ServerSocket::new should succeed");
        assert_eq!(server.get_local_port(), 9090);
    }

    /// `getInputStream` on a valid but unconnected socket must raise
    /// `IOException` (not connected) and return the 0 sentinel.
    #[test]
    fn test_get_input_stream_on_unconnected_socket_raises_io_exception() {
        let h = crate::native::handles::register_locked(Socket::new("127.0.0.1", 0));
        let result = __axle_stdlib_net_Socket_getInputStream(h, ptr::null_mut());
        assert_eq!(
            result, 0,
            "getInputStream must return the 0 sentinel when the socket is not connected"
        );
        crate::native::handles::release::<LockedSocket>(h);
    }

    /// `getOutputStream` on a valid but unconnected socket must raise
    /// `IOException` (not connected) and return the 0 sentinel.
    #[test]
    fn test_get_output_stream_on_unconnected_socket_raises_io_exception() {
        let h = crate::native::handles::register_locked(Socket::new("127.0.0.1", 0));
        let result = __axle_stdlib_net_Socket_getOutputStream(h, ptr::null_mut());
        assert_eq!(
            result, 0,
            "getOutputStream must return the 0 sentinel when the socket is not connected"
        );
        crate::native::handles::release::<LockedSocket>(h);
    }

    /// A loopback accept produces a connected socket; `getInputStream` and
    /// `getOutputStream` on that socket must return non-zero handles.
    #[test]
    fn test_get_streams_on_connected_socket_returns_nonzero_handles() {
        let listener =
            std::net::TcpListener::bind("127.0.0.1:0").expect("bind loopback listener");
        let port = listener
            .local_addr()
            .expect("local_addr")
            .port();

        // Connect before accepting so the OS completes the handshake.
        let client_tcp =
            std::net::TcpStream::connect(("127.0.0.1", port)).expect("connect to loopback");
        let (server_tcp, _addr) = listener.accept().expect("accept");

        // Build a connected Socket from the client side.
        let mut client = Socket::new("127.0.0.1", port);
        *client.stream.lock() = Some(client_tcp);
        client.connected = true;
        let ch = crate::native::handles::register_locked(client);

        let is_h = __axle_stdlib_net_Socket_getInputStream(ch, ptr::null_mut());
        let os_h = __axle_stdlib_net_Socket_getOutputStream(ch, ptr::null_mut());

        assert!(is_h != 0, "getInputStream must return a non-zero handle");
        assert!(os_h != 0, "getOutputStream must return a non-zero handle");

        // Clean up: drop the peer tcp stream, then release handles.
        drop(server_tcp);
        crate::native::handles::release::<InputStream>(is_h);
        crate::native::handles::release::<OutputStream>(os_h);
        crate::native::handles::release::<LockedSocket>(ch);
    }

    /// `InputStream::read` on a loopback pair returns exactly the bytes
    /// written on the peer side.
    #[test]
    fn test_input_stream_read_returns_written_bytes() {
        let listener =
            std::net::TcpListener::bind("127.0.0.1:0").expect("bind loopback listener");
        let port = listener.local_addr().expect("local_addr").port();

        let mut writer_tcp =
            std::net::TcpStream::connect(("127.0.0.1", port)).expect("connect");
        let (reader_tcp, _addr) = listener.accept().expect("accept");

        writer_tcp.write_all(b"hello").expect("write");
        writer_tcp
            .shutdown(Shutdown::Write)
            .expect("shutdown write");

        let inp = InputStream {
            stream: Arc::new(Mutex::new(Some(reader_tcp))),
        };
        let got = inp.read(64).expect("read should succeed");
        assert_eq!(got, "hello");
    }

    /// `OutputStream::write_data` then `flush` deliver bytes to a loopback
    /// peer without error.
    #[test]
    fn test_output_stream_write_delivers_bytes() {
        let listener =
            std::net::TcpListener::bind("127.0.0.1:0").expect("bind loopback listener");
        let port = listener.local_addr().expect("local_addr").port();

        let writer_tcp =
            std::net::TcpStream::connect(("127.0.0.1", port)).expect("connect");
        let (mut reader_tcp, _addr) = listener.accept().expect("accept");

        let out = OutputStream {
            stream: Arc::new(Mutex::new(Some(writer_tcp))),
        };
        out.write_data(b"world").expect("write_data");
        out.flush().expect("flush");
        // Shut down so the reader gets EOF.
        if let Some(s) = out.stream.lock().as_ref() {
            let _ = s.shutdown(Shutdown::Write);
        }

        let mut buf = Vec::new();
        reader_tcp.read_to_end(&mut buf).expect("read_to_end");
        assert_eq!(&buf, b"world");
    }
}
