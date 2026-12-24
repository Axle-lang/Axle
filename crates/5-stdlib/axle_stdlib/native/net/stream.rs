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

use core::slice;
use std::sync::Arc;

use axle_common::lang::exception_name;

use axle_runtime::coro::register_ready;
use axle_runtime::marshal::AxleException;
use axle_stdlib_macros::axle_native;

use super::refusal::{network_refusal, Refusal, Subject};
use super::socket::SharedStream;
use super::stream_wait::{self, Source};
use super::sys::{Shutdown, Sock, SysError};
use crate::native::caller_buffer::Destination;
use crate::native::class_names::{SOCKET_INPUT_STREAM, SOCKET_OUTPUT_STREAM};
use crate::native::errors::AxleResult;
use crate::native::handles;

/// Largest read accepted in one `readInto` call; a `max` above this is
/// clamped down so a hostile or mistyped count cannot request a huge read.
const MAX_READ_BYTES: usize = 65536;

/// Answered by `readInto` once it has raised an `IOException`, so the
/// Axle side can tell a failure from the `0` that means EOF.
const READ_FAILED: i32 = -1;

/// Message of the `IOException` a read with no room to write
/// into raises.
const INVALID_READ_REQUEST_MESSAGE: &str = "socket read: null buffer or non-positive length";

/// Message of the `IOException` a write from no buffer, or of a negative
/// length, raises: the bytes the caller meant to send would be dropped.
const INVALID_WRITE_REQUEST_MESSAGE: &str = "socket write: null buffer or negative length";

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
    /// [`super::stream_wait`].
    pub fn read_into(&self, buf: &mut [u8]) -> AxleResult<usize> {
        let sock = self.connected()?;
        // SAFETY: `buf` is borrowed for the whole call, which ends with the wait.
        let into = unsafe { Destination::new(buf.as_mut_ptr(), buf.len()) };
        stream_wait::read(&sock, into)
    }

    /// A share of the live descriptor, taken so the wait holds no lock.
    fn connected(&self) -> AxleResult<Arc<Sock>> {
        let live = self.stream.lock().as_ref().map(Arc::clone);
        live.ok_or_else(|| network_refusal(Subject::InputStream, Refusal::ClosedOrNotConnected))
    }

    /// End the read direction: a read waiting on the socket answers end of
    /// stream within a readiness slice, and the peer is told nothing until it
    /// writes. The write direction is untouched.
    ///
    /// The mark goes up before the shutdown, because Winsock's shutdown leaves
    /// a wait that `select` does not report readable asleep; the mark is what
    /// the wait reads between slices.
    pub fn close(&self) {
        if let Some(sock) = self.stream.lock().as_ref() {
            sock.mark_read_closed();
            let _ = sock.shutdown(Shutdown::Read);
            // A machine's wait sits on an event queue, which a shutdown of one
            // direction need not reach.
            sock.abandon();
        }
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
    /// ends the write with an error.
    pub fn write_data(&self, data: &[u8]) -> AxleResult<()> {
        let sock = self.writable()?;
        // SAFETY: `data` is borrowed for the whole call, which ends with the wait.
        let from = unsafe { Source::new(data.as_ptr(), data.len()) };
        stream_wait::write(&sock, from)
    }

    /// A share of the live descriptor, refused once its write side is closed.
    fn writable(&self) -> AxleResult<Arc<Sock>> {
        let live = self.stream.lock().as_ref().map(Arc::clone);
        let refused = |reason| network_refusal(Subject::OutputStream, reason);
        let sock = live.ok_or_else(|| refused(Refusal::ClosedOrNotConnected))?;
        match sock.is_write_closed() {
            true => Err(refused(Refusal::AlreadyClosed)),
            false => Ok(sock),
        }
    }

    /// End the write direction: the peer reads end of stream, a write waiting on
    /// the socket ends with an error within a readiness slice, and later writes
    /// are refused as already closed. The read direction is untouched.
    ///
    /// A write the shutdown cannot wake — Winsock's leaves one sleeping — would
    /// otherwise outlive the stream that was closed under it.
    pub fn close(&self) {
        if let Some(sock) = self.stream.lock().as_ref() {
            sock.mark_write_closed();
            let _ = sock.shutdown(Shutdown::Write);
            // A machine's wait sits on an event queue, which a shutdown of one
            // direction need not reach.
            sock.abandon();
        }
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
/// EOF, [`READ_FAILED`] once an exception has been raised.
///
/// A null buffer or a non-positive `max` is the caller's bad request and
/// raises the shim's `IOException`: answering `0` would read as end of
/// stream, and a body reader would stop early on its own mistake.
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
    let Some(room) = room_asked_for(buf, max) else {
        return READ_FAILED;
    };
    // SAFETY: `buf` is a `ptr` the Axle caller decayed from an `i8[]` of
    // at least `max` elements, and `room <= max`. The slice does not
    // outlive this call, and the buffer is not aliased while the read
    // runs — the caller holds it and blocks here.
    let slice = unsafe { slice::from_raw_parts_mut(buf, room) };
    handles::with_or_raise::<SocketInputStream, _, _>(
        handle,
        handles::HandleRaise::io(SOCKET_INPUT_STREAM),
        READ_FAILED,
        |inp| inp.read_into(slice).map(|n| n as i32),
    )
}

/// `streamReadInto`'s suspend form. A read refused here has raised already, and
/// the caller polls for it before it awaits anything.
#[axle_native]
fn __axle_stdlib_net___pollStreamReadInto(
    handle: i64,
    buf: *mut u8,
    max: i32,
    _err: *mut AxleException,
) -> i64 {
    let Some(room) = room_asked_for(buf, max) else {
        return 0;
    };
    handles::with_or_raise::<SocketInputStream, _, _>(
        handle,
        handles::HandleRaise::io(SOCKET_INPUT_STREAM),
        0,
        |inp| {
            // SAFETY: `room` elements of the caller's `i8[]`, which its frame
            // holds until the await that ends the wait.
            let into = unsafe { Destination::new(buf, room) };
            stream_wait::read_future(inp.connected()?, into, READ_FAILED)
        },
    )
}

/// How many bytes a read of `max` into `buf` may fill, `None` with the raise
/// armed when there is no room to write into.
fn room_asked_for(buf: *mut u8, max: i32) -> Option<usize> {
    match usize::try_from(max) {
        Ok(asked @ 1..) if !buf.is_null() => Some(asked.min(MAX_READ_BYTES)),
        Ok(_) | Err(_) => {
            AxleException::raise(exception_name::IO_EXCEPTION, INVALID_READ_REQUEST_MESSAGE);
            None
        }
    }
}

#[axle_native]
fn __axle_stdlib_net_SocketInputStream_close(handle: i64, _err: *mut AxleException) {
    handles::with::<SocketInputStream, ()>(handle, SocketInputStream::close);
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
    let Some(count @ 1..) = bytes_to_send(buf, len) else {
        return;
    };
    // SAFETY: `buf` is a `ptr` the Axle caller decayed from an `i8[]` of
    // at least `len` elements. The slice is read-only and does not
    // outlive this call.
    let slice = unsafe { slice::from_raw_parts(buf, count) };
    handles::with_or_raise::<SocketOutputStream, _, _>(
        handle,
        handles::HandleRaise::io(SOCKET_OUTPUT_STREAM),
        (),
        |out| out.write_data(slice),
    );
}

/// `streamWriteFrom`'s suspend form.
#[axle_native]
fn __axle_stdlib_net___pollStreamWriteFrom(
    handle: i64,
    buf: *const u8,
    len: i32,
    _err: *mut AxleException,
) -> i64 {
    let count = match bytes_to_send(buf, len) {
        Some(0) => return register_ready(0),
        Some(count) => count,
        None => return 0,
    };
    handles::with_or_raise::<SocketOutputStream, _, _>(
        handle,
        handles::HandleRaise::io(SOCKET_OUTPUT_STREAM),
        0,
        |out| {
            // SAFETY: `count` elements of the caller's `i8[]`, which its frame
            // holds until the await that ends the wait.
            let from = unsafe { Source::new(buf, count) };
            stream_wait::write_future(out.writable()?, from)
        },
    )
}

/// How many bytes a write of `len` from `buf` sends, `None` with the raise armed
/// for a request that would drop them.
fn bytes_to_send(buf: *const u8, len: i32) -> Option<usize> {
    match usize::try_from(len) {
        Ok(0) => Some(0),
        Ok(count) if !buf.is_null() => Some(count),
        Ok(_) | Err(_) => {
            AxleException::raise(exception_name::IO_EXCEPTION, INVALID_WRITE_REQUEST_MESSAGE);
            None
        }
    }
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
    handles::with::<SocketOutputStream, ()>(handle, SocketOutputStream::close);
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

    /// A read with no room to write into is a failure, never the `0` that
    /// means end of stream.
    #[test]
    fn test_stream_read_into_without_a_buffer_answers_failure_not_eof() {
        let answer =
            __axle_stdlib_net_streamReadInto(0, std::ptr::null_mut(), 16, std::ptr::null_mut());
        assert_eq!(answer, READ_FAILED);
    }

    /// A write from no buffer raises instead of dropping the bytes it was
    /// asked to send, and a zero-length write is the no-op it reads as.
    #[test]
    fn test_stream_write_from_without_a_buffer_raises() {
        AxleException::reset_last_raised();
        __axle_stdlib_net_streamWriteFrom(0, std::ptr::null(), 16, std::ptr::null_mut());
        let raised = AxleException::last_raised().map(|(class, _)| class);
        AxleException::reset_last_raised();
        // SAFETY: the take hands this thread's armed exception (or null) to
        // this frame, its one owner, and the free releases it once.
        unsafe {
            axle_runtime::exception::axle_exception_free(
                axle_runtime::exception::axle_take_exception(),
            )
        };
        assert_eq!(raised.as_deref(), Some(exception_name::IO_EXCEPTION));

        __axle_stdlib_net_streamWriteFrom(0, std::ptr::null(), 0, std::ptr::null_mut());
        assert!(
            AxleException::last_raised().is_none(),
            "zero bytes is a no-op"
        );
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

    /// Closing the input stream ends a read parked on it as end of stream within
    /// a readiness slice or two, with the socket itself still open — on Windows
    /// the stream's own shutdown does not wake the wait, so the read mark does.
    #[test]
    fn test_input_stream_close_ends_a_parked_read_as_end_of_stream() {
        let (_peer, reader) = loopback_pair();
        let shared = shared_stream(reader);
        let parked = SocketInputStream::from_shared(Arc::clone(&shared));
        let closer = SocketInputStream::from_shared(shared);
        let reading = std::thread::spawn(move || {
            let mut buf = [0u8; 8];
            parked.read_into(&mut buf)
        });
        std::thread::sleep(Duration::from_millis(300));

        let started = Instant::now();
        closer.close();
        let read = reading.join().expect("the reading thread must not panic");
        assert!(
            matches!(read, Ok(0)),
            "closing the input stream must end the parked read as end of stream: {read:?}"
        );
        assert!(
            started.elapsed() < Duration::from_millis(1000),
            "the read ended {:?} after the close",
            started.elapsed()
        );
    }

    /// Writes to a peer that never reads park once the kernel stops taking
    /// bytes; closing the output stream must end the parked write with an error
    /// rather than leave it to the peer or a deadline.
    ///
    /// The buffer is filled by writing chunks until the writer stops making
    /// progress, not by one large write: Winsock accepts a single oversized send
    /// whole, so how much it takes to park depends on the platform's tuning.
    #[test]
    fn test_output_stream_close_ends_a_write_parked_on_a_mute_peer() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        const CHUNK_BYTES: usize = 1024 * 1024;
        // A ceiling so a kernel that never fills fails the test instead of
        // writing for ever.
        const CHUNK_CEILING: usize = 4096;

        let (writer, _mute_peer) = loopback_pair();
        let shared = shared_stream(writer);
        let parked = SocketOutputStream::from_shared(Arc::clone(&shared));
        let closer = SocketOutputStream::from_shared(shared);
        let written = Arc::new(AtomicUsize::new(0));
        let progress = Arc::clone(&written);
        let writing = std::thread::spawn(move || -> AxleResult<()> {
            let chunk = vec![0u8; CHUNK_BYTES];
            for _ in 0..CHUNK_CEILING {
                parked.write_data(&chunk)?;
                progress.fetch_add(1, Ordering::Release);
            }
            Ok(())
        });

        // Parked: no chunk completed over a stretch long enough to be a stall.
        let mut seen = usize::MAX;
        while seen != written.load(Ordering::Acquire) {
            seen = written.load(Ordering::Acquire);
            std::thread::sleep(Duration::from_millis(500));
            assert!(!writing.is_finished(), "the writer never parked");
        }

        let started = Instant::now();
        closer.close();
        let wrote = writing.join().expect("the writing thread must not panic");
        assert!(
            wrote.is_err(),
            "closing the output stream must end the parked write with an error"
        );
        assert!(
            started.elapsed() < Duration::from_millis(1000),
            "the write ended {:?} after the close",
            started.elapsed()
        );
    }

    /// Closing the output stream leaves the read direction alone.
    #[test]
    fn test_output_stream_close_leaves_reads_open() {
        let (writer, reader) = loopback_pair();
        let shared = shared_stream(reader);
        let inp = SocketInputStream::from_shared(Arc::clone(&shared));
        let out = SocketOutputStream::from_shared(shared);
        out.close();
        writer.send_all(b"still").expect("the peer writes");
        let mut buf = [0u8; 8];
        let n = inp.read_into(&mut buf).expect("the read direction is open");
        assert_eq!(&buf[..n], b"still");
        assert!(out.write_data(b"x").is_err(), "writes are refused");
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
