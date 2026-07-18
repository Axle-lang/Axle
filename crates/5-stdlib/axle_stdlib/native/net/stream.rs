//! `InputStream` (readable) and `OutputStream` (writable) byte streams
//! over a connected `Socket`.
//!
//! Each holds a cloned `Arc` of the originating socket's inner `TcpStream`
//! mutex (`super::socket::SharedStream`), so the socket and its two streams
//! share one live `TcpStream` without any outer lock contention. They are
//! registered as plain `Box<T>` handles (not `Mutex<T>`) because their only
//! mutable state is the already-`Mutex`-guarded `TcpStream`. Obtained from
//! `Socket.getInputStream()` / `getOutputStream()` (see [`super::socket`]).

#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::io::{Read, Write};
use std::net::Shutdown;

use axle_runtime::marshal::{AxleException, AxleString};
use axle_stdlib_macros::axle_native;

use super::socket::SharedStream;
use crate::native::errors::{AxleError, AxleResult};
use crate::native::handles;

pub(crate) const INPUT_STREAM_CLASS: &str = "InputStream";
pub(crate) const OUTPUT_STREAM_CLASS: &str = "OutputStream";

/// Largest read accepted in one `InputStream.read` call; a `max` above this
/// is clamped down so a hostile or mistyped count can't request a huge buffer.
const MAX_READ_BYTES: usize = 65536;

// ============================================================================
// InputStream — readable byte stream sharing the socket's TcpStream Arc
// ============================================================================

/// Readable byte stream created by `Socket.getInputStream()`. Shares the
/// originating socket's inner `TcpStream` mutex so reads interleave correctly
/// with the socket's own blocking operations.
pub struct InputStream {
    stream: SharedStream,
}

impl InputStream {
    /// Build a stream sharing `stream` with its originating socket.
    pub(crate) fn from_shared(stream: SharedStream) -> Self {
        Self { stream }
    }

    /// Read up to `max` bytes. Returns an empty `String` on EOF (peer
    /// closed the write side). Raises `AxleError::Network` on a real
    /// I/O error or when the stream has been cleared by `close()`.
    pub fn read(&self, max: usize) -> AxleResult<String> {
        let cap = max.clamp(1, MAX_READ_BYTES);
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
/// originating socket's inner `TcpStream` mutex.
pub struct OutputStream {
    stream: SharedStream,
}

impl OutputStream {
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
fn __axle_stdlib_net_OutputStream_write(handle: i64, data: AxleString, _err: *mut AxleException) {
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

#[cfg(test)]
mod tests {
    use super::*;
    use parking_lot::Mutex;
    use std::sync::Arc;

    /// `InputStream::read` on a loopback pair returns exactly the bytes
    /// written on the peer side.
    #[test]
    fn test_input_stream_read_returns_written_bytes() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind loopback listener");
        let port = listener.local_addr().expect("local_addr").port();

        let mut writer_tcp = std::net::TcpStream::connect(("127.0.0.1", port)).expect("connect");
        let (reader_tcp, _addr) = listener.accept().expect("accept");

        writer_tcp.write_all(b"hello").expect("write");
        writer_tcp
            .shutdown(Shutdown::Write)
            .expect("shutdown write");

        let inp = InputStream::from_shared(Arc::new(Mutex::new(Some(reader_tcp))));
        let got = inp.read(64).expect("read should succeed");
        assert_eq!(got, "hello");
    }

    /// `OutputStream::write_data` then `flush` deliver bytes to a loopback
    /// peer without error.
    #[test]
    fn test_output_stream_write_delivers_bytes() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind loopback listener");
        let port = listener.local_addr().expect("local_addr").port();

        let writer_tcp = std::net::TcpStream::connect(("127.0.0.1", port)).expect("connect");
        let (mut reader_tcp, _addr) = listener.accept().expect("accept");

        let out = OutputStream::from_shared(Arc::new(Mutex::new(Some(writer_tcp))));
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
