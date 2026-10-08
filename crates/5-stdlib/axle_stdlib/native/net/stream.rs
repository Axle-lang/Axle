//! `SocketInputStream` (readable) and `SocketOutputStream` (writable) byte
//! streams over a connected `Socket`.
//!
//! # Pipeline role
//!
//! Each holds a cloned `Arc` of the originating socket's inner mutex
//! ([`SharedStream`]), so the socket and its two streams drive one live
//! connection without any outer lock contention. They are registered as
//! plain `Box<T>` handles (not `Mutex<T>`) because their only mutable state
//! is the already-`Mutex`-guarded socket. Obtained from
//! `Socket.getInputStream()` / `getOutputStream()` (see [`super::socket`]).
//!
//! # Entry / exit invariants
//!
//! Entry: the shared socket may already have been taken by `close()`; every
//! operation here answers that as an error rather than as an empty read.
//!
//! Exit: the boundary speaks **bytes**. `read_into` fills a caller-supplied
//! buffer and answers a count; decoding here would take a decision that is
//! the caller's, since a lossy UTF-8 reading turns every byte that is not
//! valid UTF-8 into a replacement character and destroys a binary payload
//! before its reader ever sees it. The `string` conveniences sit one level
//! up, in Axle, over these two calls.

#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::slice;
use std::sync::Arc;

use axle_runtime::marshal::AxleException;
use axle_stdlib_macros::axle_native;

use super::blocking;
use super::refusal::{network_refusal, Refusal, Subject};
use super::socket::SharedStream;
use super::sys::{Shutdown, SysError};
use crate::native::class_names::{SOCKET_INPUT_STREAM, SOCKET_OUTPUT_STREAM};
use crate::native::errors::{AxleError, AxleResult};
use crate::native::handles;

/// Largest read accepted in one `readInto` call; a `max` above this is
/// clamped down so a hostile or mistyped count cannot request a huge read.
const MAX_READ_BYTES: usize = 65536;

/// Answered by `readInto` once it has raised an `IOException`, so the
/// Axle side can tell a failure from the `0` that means EOF.
const READ_FAILED: i32 = -1;

// ============================================================================
// SocketInputStream — readable byte stream sharing the socket's Arc
// ============================================================================

/// Readable byte stream created by `Socket.getInputStream()`. Shares the
/// originating socket's inner mutex so reads interleave correctly with the
/// socket's own blocking operations.
pub struct SocketInputStream {
    stream: SharedStream,
}

impl SocketInputStream {
    /// Build a stream sharing `stream` with its originating socket.
    pub(crate) fn from_shared(stream: SharedStream) -> Self {
        Self { stream }
    }

    /// Read up to `buf.len()` bytes into `buf`, answering the count. `0`
    /// means end of stream: the peer closed its write side, or a sibling's
    /// `close()` reached the read while it waited. A real I/O failure, and a
    /// stream `close()` had already cleared before the call, are both errors.
    ///
    /// Bytes, not text: whether what arrived is UTF-8 is the caller's
    /// question, and only the caller can answer it without loss.
    ///
    /// The wait leaves the carrier with no lock held — see
    /// [`super::blocking`]. The worker waits for readiness in slices and reads
    /// the socket's close mark between them ([`super::sys::BlockingWait`]),
    /// which is how a close reaches it where `shutdown` leaves a blocked `recv`
    /// asleep.
    pub fn read_into(&self, buf: &mut [u8]) -> AxleResult<usize> {
        let sock =
            self.stream.lock().as_ref().map(Arc::clone).ok_or_else(|| {
                network_refusal(Subject::InputStream, Refusal::ClosedOrNotConnected)
            })?;
        // Non-blocking: what already arrived needs no worker and no copy.
        if sock.is_nonblocking() {
            match sock.recv(buf) {
                Err(e) if e.is_would_block() => {}
                Err(_) if sock.is_closed() => return Ok(0),
                done => return done.map_err(|e| AxleError::Network(e.to_string())),
            }
        }
        let wait = sock.blocking_wait();
        let wanted = buf.len();
        // A borrow cannot cross the `'static` hand-off: the worker fills its
        // own `Vec`, copied back below.
        let (read, filled) = blocking::offload(move || {
            let mut owned = vec![0u8; wanted];
            let read = wait
                .recv(&mut owned)
                .map_err(|e| AxleError::Network(e.to_string()))?;
            Ok::<_, AxleError>((read, owned))
        })??;
        // `read` never exceeds `wanted`, so both windows exist; a count a broken
        // seam reported past that simply copies nothing.
        if let (Some(dst), Some(src)) = (buf.get_mut(..read), filled.get(..read)) {
            dst.copy_from_slice(src);
        }
        Ok(read)
    }
}

// ============================================================================
// SocketOutputStream — writable byte stream sharing the socket's Arc
// ============================================================================

/// Writable byte stream created by `Socket.getOutputStream()`. Shares the
/// originating socket's inner mutex.
pub struct SocketOutputStream {
    stream: SharedStream,
}

impl SocketOutputStream {
    /// Build a stream sharing `stream` with its originating socket.
    pub(crate) fn from_shared(stream: SharedStream) -> Self {
        Self { stream }
    }

    /// Write all bytes of `data` to the peer, blocking until every byte has
    /// been accepted by the OS send buffer.
    ///
    /// Waits as [`SocketInputStream::read_into`] does; a sibling's `close()`
    /// ends the write with an error at the next readiness slice.
    pub fn write_data(&self, data: &[u8]) -> AxleResult<()> {
        let sock =
            self.stream.lock().as_ref().map(Arc::clone).ok_or_else(|| {
                network_refusal(Subject::OutputStream, Refusal::ClosedOrNotConnected)
            })?;
        // In place first, as `read_into` does: only the refused tail leaves.
        let mut sent = 0usize;
        if sock.is_nonblocking() {
            while sent < data.len() {
                let chunk = data.get(sent..).unwrap_or(&[]);
                match sock.send(chunk) {
                    Ok(0) => {
                        return Err(network_refusal(Subject::OutputStream, Refusal::PeerClosed))
                    }
                    Ok(wrote) => sent += wrote,
                    Err(e) if e.is_would_block() => break,
                    Err(e) => return Err(AxleError::Network(e.to_string())),
                }
            }
            if sent == data.len() {
                return Ok(());
            }
        }
        let wait = sock.blocking_wait();
        // See `read_into`: the borrow cannot cross, so the closure owns a copy
        // of what is left.
        let owned = data.get(sent..).unwrap_or(&[]).to_vec();
        blocking::offload(move || {
            wait.send_all(&owned)
                .map_err(|e| AxleError::Network(e.to_string()))
        })?
    }

    /// Flush. There is no userspace buffering to drain — the kernel owns the
    /// send buffer — so what this does is surface a socket error the last
    /// write left pending, which is the half of "flush" a caller can act on.
    pub fn flush(&self) -> AxleResult<()> {
        let guard = self.stream.lock();
        let sock = guard
            .as_ref()
            .ok_or_else(|| network_refusal(Subject::OutputStream, Refusal::ClosedOrNotConnected))?;
        match sock.take_error() {
            Ok(None) => Ok(()),
            Ok(Some(code)) => Err(network_refusal(
                Subject::Flush,
                Refusal::Failed(&SysError::Os(code)),
            )),
            Err(e) => Err(network_refusal(Subject::Flush, Refusal::Failed(&e))),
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
    let slice = unsafe { slice::from_raw_parts_mut(buf, cap) };
    handles::with_or_raise::<SocketInputStream, _, _>(
        handle,
        handles::HandleRaise::io(SOCKET_INPUT_STREAM),
        READ_FAILED,
        |inp| inp.read_into(slice).map(|n| n as i32),
    )
}

#[axle_native]
fn __axle_stdlib_net_SocketInputStream_close(handle: i64, _err: *mut AxleException) {
    // Best-effort shutdown of the read side — inform the peer of EOF on
    // this direction without closing the write side.
    handles::with::<SocketInputStream, ()>(handle, |inp| {
        if let Some(sock) = inp.stream.lock().as_ref() {
            let _ = sock.shutdown(Shutdown::Read);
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
    let slice = unsafe { slice::from_raw_parts(buf, len as usize) };
    handles::with_or_raise::<SocketOutputStream, _, _>(
        handle,
        handles::HandleRaise::io(SOCKET_OUTPUT_STREAM),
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
        handles::HandleRaise::io(SOCKET_OUTPUT_STREAM),
        (),
        |out| out.flush(),
    );
}

#[axle_native]
fn __axle_stdlib_net_SocketOutputStream_close(handle: i64, _err: *mut AxleException) {
    // Best-effort shutdown of the write side — sends a FIN to the peer.
    handles::with::<SocketOutputStream, ()>(handle, |out| {
        if let Some(sock) = out.stream.lock().as_ref() {
            let _ = sock.shutdown(Shutdown::Write);
        }
    });
}

#[axle_native]
fn __axle_stdlib_net_SocketOutputStream___release(handle: i64) {
    handles::release::<SocketOutputStream>(handle);
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use axle_runtime::sync::Mutex;

    use super::*;
    use crate::native::net::addr::{IpAddr, SocketAddr};
    use crate::native::net::socket::{SharedStream, Socket};
    use crate::native::net::sys::Sock;

    /// A connected loopback pair, built through this group's own socket
    /// seam rather than through a second networking stack.
    fn loopback_pair() -> (Sock, Sock) {
        let any = SocketAddr::new(IpAddr::V4([127, 0, 0, 1]), 0);
        let listener = Sock::bind_listen(&any, 4).expect("bind a loopback listener");
        let bound = listener.local_addr().expect("the bound address");
        let client = Sock::connect_timeout(&bound, Duration::from_secs(5)).expect("connect");
        let (peer, _addr) = listener.accept().expect("accept");
        (client, peer)
    }

    /// A shared socket table holding one live descriptor — the shape
    /// `Socket::from_accepted` builds, and what a `Socket` hands a stream.
    fn shared_stream(sock: Sock) -> SharedStream {
        Arc::new(Mutex::new(Some(Arc::new(sock))))
    }

    /// `read_into` on a loopback pair returns exactly the bytes written on
    /// the peer side, and reports the count rather than a string.
    #[test]
    fn test_input_stream_read_into_returns_written_bytes() {
        let (writer, reader) = loopback_pair();
        writer.send_all(b"hello").expect("write");
        writer
            .shutdown(Shutdown::Write)
            .expect("shutdown the write side");

        let inp = SocketInputStream::from_shared(shared_stream(reader));
        let mut buf = [0u8; 64];
        let n = inp.read_into(&mut buf).expect("read should succeed");
        assert_eq!(&buf[..n], b"hello");
    }

    /// A byte that is not valid UTF-8 survives the boundary unchanged. A
    /// lossy text reading here would replace it, corrupting any binary body
    /// before its caller saw it.
    #[test]
    fn test_input_stream_read_into_preserves_non_utf8_bytes() {
        let (writer, reader) = loopback_pair();
        let payload: [u8; 4] = [0x00, 0x80, 0xFF, 0xFE];
        writer.send_all(&payload).expect("write");
        writer
            .shutdown(Shutdown::Write)
            .expect("shutdown the write side");

        let inp = SocketInputStream::from_shared(shared_stream(reader));
        let mut buf = [0u8; 16];
        let n = inp.read_into(&mut buf).expect("read should succeed");
        assert_eq!(&buf[..n], &payload, "every byte must survive verbatim");
    }

    /// A read on a stream whose socket was cleared by `close()` is an
    /// error, not a silent empty result — the caller must be able to tell
    /// "closed" from "EOF".
    #[test]
    fn test_input_stream_read_into_on_closed_stream_errors() {
        let inp = SocketInputStream::from_shared(Arc::new(Mutex::new(None)));
        let mut buf = [0u8; 8];
        assert!(inp.read_into(&mut buf).is_err());
    }

    /// A read parked on a blocking descriptor must not hold the socket's lock,
    /// and a sibling's `close()` must end it: `close()` returns at once, and
    /// the read answers end of stream on every platform.
    ///
    /// The lock half is a deadlock on a carrier, observable here from a plain
    /// OS thread. The ending half is the platform's to lose: a unix `shutdown`
    /// wakes a blocked `recv`, Winsock's does not. The deadline is only the
    /// test's bound: a read that ends at it ended because nothing else did.
    #[test]
    fn test_input_stream_read_into_releases_the_socket_lock_while_parked() {
        let (_peer, reader) = loopback_pair();
        let peer_addr = SocketAddr::new(IpAddr::V4([127, 0, 0, 1]), 0);
        let mut client = Socket::from_accepted(reader, peer_addr);
        client
            .set_timeout_millis(3000)
            .expect("a connected socket accepts a deadline");

        let inp = SocketInputStream::from_shared(client.clone_stream_arc());
        let reading = std::thread::spawn(move || {
            let mut buf = [0u8; 8];
            inp.read_into(&mut buf)
        });

        // Let the read reach its wait.
        std::thread::sleep(Duration::from_millis(500));

        let started = Instant::now();
        let closed = client.close();
        let close_took = started.elapsed();
        let read = reading.join().expect("the reading thread must not panic");
        let read_took = started.elapsed();

        assert!(closed.is_ok(), "close() must return: {closed:?}");
        assert!(
            close_took < Duration::from_millis(1500),
            "close() must not wait out the parked read; it waited on the lock for {close_took:?}"
        );
        assert!(
            matches!(read, Ok(0)),
            "close() must end a parked read as end of stream: {read:?}"
        );
        assert!(
            read_took < Duration::from_millis(1500),
            "the read ended {read_took:?} after the close — at its own deadline, not at the close"
        );
    }

    /// `write_data` then `flush` deliver bytes to a loopback peer without
    /// error.
    #[test]
    fn test_output_stream_write_delivers_bytes() {
        let (writer, reader) = loopback_pair();
        let out = SocketOutputStream::from_shared(shared_stream(writer));
        out.write_data(b"world").expect("write_data");
        out.flush().expect("flush");

        let mut buf = [0u8; 16];
        let n = reader.recv(&mut buf).expect("the peer reads what was sent");
        assert_eq!(&buf[..n], b"world");
    }

    /// A write on a cleared stream is an error rather than a silent drop.
    #[test]
    fn test_output_stream_write_on_closed_stream_errors() {
        let out = SocketOutputStream::from_shared(Arc::new(Mutex::new(None)));
        assert!(out.write_data(b"x").is_err());
    }

    /// And so is a flush — a caller must not read "nothing pending" off a
    /// stream that no longer has a socket.
    #[test]
    fn test_output_stream_flush_on_closed_stream_errors() {
        let out = SocketOutputStream::from_shared(Arc::new(Mutex::new(None)));
        assert!(out.flush().is_err());
    }
}
