//! `SocketInputStream` (readable) and `SocketOutputStream` (writable)
//! byte streams over a connected `Socket`.
//!
//! Each holds a cloned `Arc` of the originating socket's inner `TcpStream`
//! mutex (`super::socket::SharedStream`), so the socket and its two streams
//! share one live `TcpStream` without any outer lock contention. They are
//! registered as plain `Box<T>` handles (not `Mutex<T>`) because their only
//! mutable state is the already-`Mutex`-guarded `TcpStream`. Obtained from
//! `Socket.getInputStream()` / `getOutputStream()` (see [`super::socket`]).
//!
//! The boundary speaks **bytes**: `read_into` fills a caller-supplied
//! buffer and answers a count. Decoding here would take a decision that is
//! the caller's: `from_utf8_lossy` turns every byte ≥ 0x80 into U+FFFD, so
//! a binary payload is destroyed before its reader ever sees it and no
//! correct HTTP client can be written above it. The `string` conveniences
//! sit one level up, in Axle, in `axle/net/net.axle`, over these two
//! calls.

#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::io::{Read, Write};
use std::net::Shutdown;

use axle_runtime::marshal::AxleException;
use axle_stdlib_macros::axle_native;

use super::socket::SharedStream;
use crate::native::errors::{AxleError, AxleResult};
use crate::native::handles;

pub(crate) const INPUT_STREAM_CLASS: &str = "SocketInputStream";
pub(crate) const OUTPUT_STREAM_CLASS: &str = "SocketOutputStream";

/// Largest read accepted in one `readInto` call; a `max` above this is
/// clamped down so a hostile or mistyped count cannot request a huge read.
const MAX_READ_BYTES: usize = 65536;

/// Answered by `readInto` once it has raised an `IOException`, so the
/// Axle side can tell a failure from the `0` that means EOF.
const READ_FAILED: i32 = -1;

// ============================================================================
// SocketInputStream — readable byte stream sharing the socket's TcpStream Arc
// ============================================================================

/// Readable byte stream created by `Socket.getInputStream()`. Shares the
/// originating socket's inner `TcpStream` mutex so reads interleave correctly
/// with the socket's own blocking operations.
pub struct SocketInputStream {
    stream: SharedStream,
}

impl SocketInputStream {
    /// Build a stream sharing `stream` with its originating socket.
    pub(crate) fn from_shared(stream: SharedStream) -> Self {
        Self { stream }
    }

    /// Read up to `buf.len()` bytes into `buf`, answering the count.
    /// `0` means EOF (the peer closed the write side). Raises
    /// `AxleError::Network` on a real I/O error or when the stream has
    /// been cleared by `close()`.
    ///
    /// Bytes, not text: whether what arrived is UTF-8 is the caller's
    /// question, and only the caller can answer it without loss.
    pub fn read_into(&self, buf: &mut [u8]) -> AxleResult<usize> {
        let mut guard = self.stream.lock();
        match guard.as_mut() {
            Some(stream) => stream
                .read(buf)
                .map_err(|e| AxleError::Network(e.to_string())),
            None => Err(AxleError::Network(
                "SocketInputStream: stream closed or not connected".to_string(),
            )),
        }
    }
}

// ============================================================================
// SocketOutputStream — writable byte stream sharing the socket's TcpStream Arc
// ============================================================================

/// Writable byte stream created by `Socket.getOutputStream()`. Shares the
/// originating socket's inner `TcpStream` mutex.
pub struct SocketOutputStream {
    stream: SharedStream,
}

impl SocketOutputStream {
    /// Build a stream sharing `stream` with its originating socket.
    pub(crate) fn from_shared(stream: SharedStream) -> Self {
        Self { stream }
    }

    /// Write all bytes of `data` to the peer, blocking until every byte
    /// has been accepted by the OS send buffer.
    pub fn write_data(&self, data: &[u8]) -> AxleResult<()> {
        let mut guard = self.stream.lock();
        match guard.as_mut() {
            Some(stream) => stream
                .write_all(data)
                .map_err(|e| AxleError::Network(e.to_string())),
            None => Err(AxleError::Network(
                "SocketOutputStream: stream closed or not connected".to_string(),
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
                "SocketOutputStream: stream closed or not connected".to_string(),
            )),
        }
    }
}

// ============================================================================
// FFI — SocketInputStream
// ============================================================================

/// The receiver's own handle.
///
/// A handle class *is* its `i64` across the FFI, so a method body has no
/// way to name it — the receiver arrives as this shim's first argument and
/// nowhere else. Returning it is what lets `readInto` delegate to the free
/// read below instead of binding a second symbol for the same operation.
#[axle_native]
fn __axle_stdlib_net_SocketInputStream_rawHandle(handle: i64) -> i64 {
    handle
}

/// The receiver's own handle — see the input stream's twin.
#[axle_native]
fn __axle_stdlib_net_SocketOutputStream_rawHandle(handle: i64) -> i64 {
    handle
}

/// Read up to `max` bytes into `buf`, answering the count read — `0` at
/// EOF, [`READ_FAILED`] once an `IOException` has been raised.
///
/// A free function taking the handle, not a method on the stream class:
/// the HTTP message parser reads through a transport that is either this
/// or TLS, and it names the one it holds by handle. `SocketInputStream`
/// delegates here rather than binding a second symbol for the same read.
///
/// `max` is clamped to [`MAX_READ_BYTES`] rather than trusted. The Axle
/// side sizes it from the buffer it allocated, so the clamp is a second
/// line — but it is the line that survives that arithmetic being wrong,
/// and the failure it prevents is a write past the end of a buffer.
#[axle_native]
fn __axle_stdlib_net_streamReadInto(
    handle: i64,
    buf: *mut u8,
    max: i32,
    _err: *mut AxleException,
) -> i32 {
    if buf.is_null() || max <= 0 {
        return 0;
    }
    let cap = (max as usize).min(MAX_READ_BYTES);
    // SAFETY: `buf` is a `ptr` the Axle caller decayed from an `i8[]` of
    // at least `max` elements, and `cap <= max`. The slice does not
    // outlive this call, and the buffer is not aliased while the read
    // runs — the caller holds it and blocks here.
    let slice = unsafe { std::slice::from_raw_parts_mut(buf, cap) };
    handles::with_or_raise::<SocketInputStream, _, _>(
        handle,
        handles::HandleRaise::io(INPUT_STREAM_CLASS),
        READ_FAILED,
        |inp| inp.read_into(slice).map(|n| n as i32),
    )
}

#[axle_native]
fn __axle_stdlib_net_SocketInputStream_close(handle: i64, _err: *mut AxleException) {
    // Best-effort shutdown of the read side — inform the peer of EOF on
    // this direction without closing the write side.
    handles::with::<SocketInputStream, ()>(handle, |inp| {
        if let Some(stream) = inp.stream.lock().as_ref() {
            let _ = stream.shutdown(Shutdown::Read);
        }
    });
}

// ============================================================================
// FFI — SocketOutputStream
// ============================================================================

/// Write exactly `len` bytes from `buf`, blocking until the OS send
/// buffer has accepted every one.
#[axle_native]
fn __axle_stdlib_net_streamWriteFrom(
    handle: i64,
    buf: *const u8,
    len: i32,
    _err: *mut AxleException,
) {
    if buf.is_null() || len <= 0 {
        return;
    }
    // SAFETY: `buf` is a `ptr` the Axle caller decayed from an `i8[]` of
    // at least `len` elements. The slice is read-only and does not
    // outlive this call.
    let slice = unsafe { std::slice::from_raw_parts(buf, len as usize) };
    handles::with_or_raise::<SocketOutputStream, _, _>(
        handle,
        handles::HandleRaise::io(OUTPUT_STREAM_CLASS),
        (),
        |out| out.write_data(slice),
    );
}

#[axle_native]
fn __axle_stdlib_net_SocketInputStream___release(handle: i64) {
    handles::release::<SocketInputStream>(handle);
}

#[axle_native]
fn __axle_stdlib_net_SocketOutputStream_flush(handle: i64, _err: *mut AxleException) {
    handles::with_or_raise::<SocketOutputStream, _, _>(
        handle,
        handles::HandleRaise::io(OUTPUT_STREAM_CLASS),
        (),
        |out| out.flush(),
    );
}

#[axle_native]
fn __axle_stdlib_net_SocketOutputStream_close(handle: i64, _err: *mut AxleException) {
    // Best-effort shutdown of the write side — sends a FIN to the peer.
    handles::with::<SocketOutputStream, ()>(handle, |out| {
        if let Some(stream) = out.stream.lock().as_ref() {
            let _ = stream.shutdown(Shutdown::Write);
        }
    });
}

#[axle_native]
fn __axle_stdlib_net_SocketOutputStream___release(handle: i64) {
    handles::release::<SocketOutputStream>(handle);
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_runtime::sync::Mutex;
    use std::sync::Arc;

    /// `read_into` on a loopback pair returns exactly the bytes written
    /// on the peer side, and reports the count rather than a string.
    #[test]
    fn test_input_stream_read_into_returns_written_bytes() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind loopback listener");
        let port = listener.local_addr().expect("local_addr").port();

        let mut writer_tcp = std::net::TcpStream::connect(("127.0.0.1", port)).expect("connect");
        let (reader_tcp, _addr) = listener.accept().expect("accept");

        writer_tcp.write_all(b"hello").expect("write");
        writer_tcp
            .shutdown(Shutdown::Write)
            .expect("shutdown write");

        let inp = SocketInputStream::from_shared(Arc::new(Mutex::new(Some(reader_tcp))));
        let mut buf = [0u8; 64];
        let n = inp.read_into(&mut buf).expect("read should succeed");
        assert_eq!(&buf[..n], b"hello");
    }

    /// A byte that is not valid UTF-8 survives the boundary unchanged.
    /// The `String::from_utf8_lossy` this replaced turned 0x80 into
    /// U+FFFD, so any binary body was corrupted before its caller saw it.
    #[test]
    fn test_input_stream_read_into_preserves_non_utf8_bytes() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind loopback listener");
        let port = listener.local_addr().expect("local_addr").port();

        let mut writer_tcp = std::net::TcpStream::connect(("127.0.0.1", port)).expect("connect");
        let (reader_tcp, _addr) = listener.accept().expect("accept");

        let payload: [u8; 4] = [0x00, 0x80, 0xFF, 0xFE];
        writer_tcp.write_all(&payload).expect("write");
        writer_tcp
            .shutdown(Shutdown::Write)
            .expect("shutdown write");

        let inp = SocketInputStream::from_shared(Arc::new(Mutex::new(Some(reader_tcp))));
        let mut buf = [0u8; 16];
        let n = inp.read_into(&mut buf).expect("read should succeed");
        assert_eq!(&buf[..n], &payload, "every byte must survive verbatim");
    }

    /// A read on a stream whose `TcpStream` was cleared by `close()` is
    /// an error, not a silent empty result — the caller must be able to
    /// tell "closed" from "EOF".
    #[test]
    fn test_input_stream_read_into_on_closed_stream_errors() {
        let inp = SocketInputStream::from_shared(Arc::new(Mutex::new(None)));
        let mut buf = [0u8; 8];
        assert!(inp.read_into(&mut buf).is_err());
    }

    /// `write_data` then `flush` deliver bytes to a loopback peer
    /// without error.
    #[test]
    fn test_output_stream_write_delivers_bytes() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind loopback listener");
        let port = listener.local_addr().expect("local_addr").port();

        let writer_tcp = std::net::TcpStream::connect(("127.0.0.1", port)).expect("connect");
        let (mut reader_tcp, _addr) = listener.accept().expect("accept");

        let out = SocketOutputStream::from_shared(Arc::new(Mutex::new(Some(writer_tcp))));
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

    /// A write on a cleared stream is an error rather than a silent drop.
    #[test]
    fn test_output_stream_write_on_closed_stream_errors() {
        let out = SocketOutputStream::from_shared(Arc::new(Mutex::new(None)));
        assert!(out.write_data(b"x").is_err());
    }
}
