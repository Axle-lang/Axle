//! `std/io` natives: a C stream whose read or write may wait.
//!
//! A regular file answers at once, and the classes of `std/io` read it in
//! place. A pipe, a FIFO or a terminal answers when somebody writes, which may
//! be a task of the same carrier: that call runs on a worker.
//!
//! Entry: a stream `std/io` holds open, and a buffer the caller keeps until the
//! wait is over. Exit: what the C library answered. Nothing raises here: the
//! classes tell an error from an end of stream, as they do for a file.

use core::ffi::c_void;
use core::slice;

use axle_runtime::blocker::BlockingCall;
use axle_runtime::fs_shims;
use axle_runtime::marshal::AxleString;
use axle_stdlib_macros::axle_native;

use crate::native::caller_buffer::Destination;
use crate::native::net::blocking;

/// What a byte read answers at the end of the stream.
const END_OF_STREAM: i32 = -1;
/// What a flush answers when bytes were lost.
const NOT_FLUSHED: i32 = -1;
const NEWLINE: u8 = b'\n';

// The C library's own calls, the ones `std/ffi/libc/fs` binds for the streams
// read in place.
extern "C" {
    fn fgetc(stream: *mut c_void) -> i32;
    fn fread(buf: *mut u8, size: usize, count: usize, stream: *mut c_void) -> usize;
    fn fwrite(buf: *const u8, size: usize, count: usize, stream: *mut c_void) -> usize;
    fn fflush(stream: *mut c_void) -> i32;
}

/// An open C stream, named by the address the Axle class holds.
#[derive(Clone, Copy)]
struct Stream {
    file: *mut c_void,
}

// SAFETY: the C library locks a stream for the length of each call, so any
// thread may make one.
unsafe impl Send for Stream {}

impl Stream {
    fn at(address: i64) -> Self {
        Self {
            file: address as *mut c_void,
        }
    }

    /// The next byte, `None` at the end of the stream or on an error.
    fn next_byte(self) -> Option<u8> {
        // SAFETY: the class holds the stream open for the whole call.
        u8::try_from(unsafe { fgetc(self.file) }).ok()
    }

    /// Fill `room` as far as the stream goes; the count is short at its end.
    fn read(self, room: &mut [u8]) -> usize {
        // SAFETY: `room` is a live buffer of the length passed, and the class
        // holds the stream open for the whole call.
        unsafe { fread(room.as_mut_ptr(), 1, room.len(), self.file) }
    }

    /// Fill `room` up to and including the next newline.
    fn read_line(self, room: &mut [u8]) -> usize {
        let mut filled = 0;
        for free in room {
            let Some(byte) = self.next_byte() else { break };
            *free = byte;
            filled += 1;
            if byte == NEWLINE {
                break;
            }
        }
        filled
    }

    fn write(self, bytes: &[u8]) -> usize {
        // SAFETY: as in `read`, over a buffer the call only reads.
        unsafe { fwrite(bytes.as_ptr(), 1, bytes.len(), self.file) }
    }

    fn flush(self) -> i32 {
        // SAFETY: the class holds the stream open for the whole call.
        unsafe { fflush(self.file) }
    }
}

/// A read that fills the caller's buffer, by whichever of [`Stream`]'s reads
/// `fill` is.
fn filling(
    stream: Stream,
    mut into: Destination,
    fill: fn(Stream, &mut [u8]) -> usize,
) -> BlockingCall<impl FnOnce() -> Vec<u8> + Send + 'static, impl FnOnce(Option<Vec<u8>>) -> i64> {
    let wanted = into.len();
    let work = move || {
        let mut read = vec![0u8; wanted];
        let count = fill(stream, &mut read);
        read.truncate(count);
        read
    };
    let BlockingCall { work, finish } = blocking::call_or(work, Vec::new());
    BlockingCall {
        work,
        finish: move |answered: Option<Vec<u8>>| {
            let read = finish(answered);
            into.receive(&read);
            count_of(read.len())
        },
    }
}

fn reading_a_byte(
    stream: Stream,
) -> BlockingCall<impl FnOnce() -> i32 + Send + 'static, impl FnOnce(Option<i32>) -> i32> {
    let next = move || stream.next_byte().map_or(END_OF_STREAM, i32::from);
    blocking::call_or(next, END_OF_STREAM)
}

/// A write of `bytes`, which the worker owns.
fn writing(
    stream: Stream,
    bytes: Vec<u8>,
) -> BlockingCall<impl FnOnce() -> i64 + Send + 'static, impl FnOnce(Option<i64>) -> i64> {
    blocking::call_or(move || count_of(stream.write(&bytes)), 0)
}

fn flushing(
    stream: Stream,
) -> BlockingCall<impl FnOnce() -> i32 + Send + 'static, impl FnOnce(Option<i32>) -> i32> {
    blocking::call_or(move || stream.flush(), NOT_FLUSHED)
}

/// A count as the `i64` the Axle side reads. A buffer never holds more.
fn count_of(bytes: usize) -> i64 {
    i64::try_from(bytes).unwrap_or(i64::MAX)
}

/// The caller's room for `len` bytes at `buf`, empty for a null or a negative
/// request.
fn room(buf: *mut u8, len: i64) -> Destination {
    let len = match buf.is_null() {
        true => 0,
        false => usize::try_from(len).unwrap_or(0),
    };
    // SAFETY: the classes of `std/io` pass a window they checked against the
    // `i8[]` it lies in, which their frame holds until the wait is over.
    unsafe { Destination::new(buf, len) }
}

/// A copy of the caller's `len` bytes at `buf`.
fn copy_of(buf: *const u8, len: i64) -> Vec<u8> {
    match usize::try_from(len) {
        Ok(len) if !buf.is_null() => {
            // SAFETY: as in `room`, over bytes the call only reads.
            unsafe { slice::from_raw_parts(buf, len) }.to_vec()
        }
        Ok(_) | Err(_) => Vec::new(),
    }
}

/// Whether a call on `stream` may wait for somebody else.
#[axle_native]
fn __axle_stdlib_io___stdioMayWait(stream: i64) -> bool {
    fs_shims::stream_may_wait(Stream::at(stream).file)
}

#[axle_native]
fn __axle_stdlib_io___stdioReadByte(stream: i64) -> i32 {
    reading_a_byte(Stream::at(stream)).wait()
}

/// `__stdioReadByte`'s suspend form.
#[axle_native]
fn __axle_stdlib_io___pollStdioReadByte(stream: i64) -> i64 {
    reading_a_byte(Stream::at(stream)).future()
}

#[axle_native]
fn __axle_stdlib_io___stdioRead(stream: i64, buf: *mut u8, len: i64) -> i64 {
    filling(Stream::at(stream), room(buf, len), Stream::read).wait()
}

/// `__stdioRead`'s suspend form.
#[axle_native]
fn __axle_stdlib_io___pollStdioRead(stream: i64, buf: *mut u8, len: i64) -> i64 {
    filling(Stream::at(stream), room(buf, len), Stream::read).future()
}

#[axle_native]
fn __axle_stdlib_io___stdioReadLine(stream: i64, buf: *mut u8, len: i64) -> i64 {
    filling(Stream::at(stream), room(buf, len), Stream::read_line).wait()
}

/// `__stdioReadLine`'s suspend form.
#[axle_native]
fn __axle_stdlib_io___pollStdioReadLine(stream: i64, buf: *mut u8, len: i64) -> i64 {
    filling(Stream::at(stream), room(buf, len), Stream::read_line).future()
}

#[axle_native]
fn __axle_stdlib_io___stdioWrite(stream: i64, buf: *const u8, len: i64) -> i64 {
    writing(Stream::at(stream), copy_of(buf, len)).wait()
}

/// `__stdioWrite`'s suspend form.
#[axle_native]
fn __axle_stdlib_io___pollStdioWrite(stream: i64, buf: *const u8, len: i64) -> i64 {
    writing(Stream::at(stream), copy_of(buf, len)).future()
}

#[axle_native]
fn __axle_stdlib_io___stdioWriteText(stream: i64, text: AxleString) -> i64 {
    writing(Stream::at(stream), text.as_str().as_bytes().to_vec()).wait()
}

/// `__stdioWriteText`'s suspend form.
#[axle_native]
fn __axle_stdlib_io___pollStdioWriteText(stream: i64, text: AxleString) -> i64 {
    writing(Stream::at(stream), text.as_str().as_bytes().to_vec()).future()
}

#[axle_native]
fn __axle_stdlib_io___stdioFlush(stream: i64) -> i32 {
    flushing(Stream::at(stream)).wait()
}

/// `__stdioFlush`'s suspend form.
#[axle_native]
fn __axle_stdlib_io___pollStdioFlush(stream: i64) -> i64 {
    flushing(Stream::at(stream)).future()
}
