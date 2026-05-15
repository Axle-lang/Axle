//! Raw byte streams — `FileInputStream`, `FileOutputStream`,
//! `ByteArrayInputStream`, `ByteArrayOutputStream`.
//!
//! Bytes flow through `string` because `i8[]` FFI marshalling
//! isn't wired yet. `BufferedReader` / `BufferedWriter` /
//! `PrintWriter` are constructed *from* these streams (the buffered
//! class takes ownership of the file, the stream becomes inert).
//!
//! All interior state is wrapped in `parking_lot::Mutex` — it never
//! poisons, so `.lock()` hands back the guard directly and an FFI
//! shim never has to `.expect()`-panic across the boundary.

#![allow(clippy::not_unsafe_ptr_arg_deref)]

use parking_lot::Mutex;

use axle_runtime::marshal::{AxleException, AxleString};
use axle_stdlib_macros::axle_native;

use crate::native::handles;

// ============================================================================
// FileInputStream
// ============================================================================
//
// Owns an open `std::fs::File` + a position cursor. `readAll`
// returns the full content, `readChunk(n)` reads up to N bytes
// and advances the cursor.

pub struct FileInputStreamHandle(pub Mutex<FileInputStreamState>);

pub struct FileInputStreamState {
    pub file: Option<std::fs::File>,
    pub remaining_at_open: u64,
}

#[axle_native]
fn __axle_stdlib_io_FileInputStream_new(path: AxleString) -> i64 {
    let opened = std::fs::File::open(path.as_str()).ok();
    let remaining = opened
        .as_ref()
        .and_then(|f| f.metadata().ok())
        .map(|m| m.len())
        .unwrap_or(0);
    handles::register(FileInputStreamHandle(Mutex::new(FileInputStreamState {
        file: opened,
        remaining_at_open: remaining,
    })))
}

#[axle_native]
fn __axle_stdlib_io_FileInputStream_readAll(handle: i64, _err: *mut AxleException) -> AxleString {
    use std::io::Read;
    handles::with_or_raise::<FileInputStreamHandle, AxleString, std::io::Error>(
        handle,
        handles::HandleRaise::io("FileInputStream"),
        AxleString::empty(),
        |fis| {
            let mut guard = fis.0.lock();
            let file = guard.file.as_mut().ok_or_else(|| {
                std::io::Error::new(std::io::ErrorKind::NotConnected, "stream already closed")
            })?;
            let mut buf = String::new();
            file.read_to_string(&mut buf)?;
            Ok(AxleString::from_rust(buf))
        },
    )
}

#[axle_native]
fn __axle_stdlib_io_FileInputStream_readChunk(
    handle: i64,
    max_bytes: i32,
    _err: *mut AxleException,
) -> AxleString {
    use std::io::Read;
    let cap = max_bytes.max(0) as usize;
    handles::with_or_raise::<FileInputStreamHandle, AxleString, std::io::Error>(
        handle,
        handles::HandleRaise::io("FileInputStream"),
        AxleString::empty(),
        |fis| {
            let mut guard = fis.0.lock();
            let file = guard.file.as_mut().ok_or_else(|| {
                std::io::Error::new(std::io::ErrorKind::NotConnected, "stream already closed")
            })?;
            let mut buf = vec![0u8; cap];
            let n = file.read(&mut buf)?;
            buf.truncate(n);
            Ok(AxleString::from_rust(
                String::from_utf8_lossy(&buf).into_owned(),
            ))
        },
    )
}

#[axle_native]
fn __axle_stdlib_io_FileInputStream_available(handle: i64) -> i32 {
    // Rough upper bound — the open metadata size at construction.
    handles::with::<FileInputStreamHandle, i32>(handle, |fis| {
        fis.0.lock().remaining_at_open.min(i32::MAX as u64) as i32
    })
    .unwrap_or(0)
}

#[axle_native]
fn __axle_stdlib_io_FileInputStream_close(handle: i64, _err: *mut AxleException) {
    handles::with::<FileInputStreamHandle, ()>(handle, |fis| {
        fis.0.lock().file = None;
    });
    handles::release::<FileInputStreamHandle>(handle);
}

// ============================================================================
// FileOutputStream
// ============================================================================

pub struct FileOutputStreamHandle(pub Mutex<Option<std::fs::File>>);

#[axle_native]
fn __axle_stdlib_io_FileOutputStream_new(path: AxleString, append: bool) -> i64 {
    let file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .append(append)
        .truncate(!append)
        .open(path.as_str())
        .ok();
    handles::register(FileOutputStreamHandle(Mutex::new(file)))
}

#[axle_native]
fn __axle_stdlib_io_FileOutputStream_write(
    handle: i64,
    content: AxleString,
    _err: *mut AxleException,
) {
    use std::io::Write;
    // Write through the held `&mut File` directly — no `try_clone`
    // syscall per call, and the cursor advances on the real handle.
    // An I/O failure (disk full, broken pipe, …) raises IOException
    // instead of being silently dropped.
    handles::with_or_raise::<FileOutputStreamHandle, (), std::io::Error>(
        handle,
        handles::HandleRaise::io("FileOutputStream"),
        (),
        |fos| {
            let mut guard = fos.0.lock();
            let file = guard.as_mut().ok_or_else(|| {
                std::io::Error::new(std::io::ErrorKind::NotConnected, "stream already closed")
            })?;
            file.write_all(content.as_str().as_bytes())?;
            Ok(())
        },
    );
}

#[axle_native]
fn __axle_stdlib_io_FileOutputStream_flush(handle: i64, _err: *mut AxleException) {
    use std::io::Write;
    handles::with_or_raise::<FileOutputStreamHandle, (), std::io::Error>(
        handle,
        handles::HandleRaise::io("FileOutputStream"),
        (),
        |fos| {
            let mut guard = fos.0.lock();
            let file = guard.as_mut().ok_or_else(|| {
                std::io::Error::new(std::io::ErrorKind::NotConnected, "stream already closed")
            })?;
            file.flush()?;
            Ok(())
        },
    );
}

#[axle_native]
fn __axle_stdlib_io_FileOutputStream_close(handle: i64, _err: *mut AxleException) {
    handles::with::<FileOutputStreamHandle, ()>(handle, |fos| {
        *fos.0.lock() = None;
    });
    handles::release::<FileOutputStreamHandle>(handle);
}

// ============================================================================
// ByteArrayInputStream
// ============================================================================

pub struct ByteArrayInputStreamHandle(pub Mutex<ByteArrayInputState>);

pub struct ByteArrayInputState {
    pub buf: Vec<u8>,
    pub cursor: usize,
}

#[axle_native]
fn __axle_stdlib_io_ByteArrayInputStream_new(content: AxleString) -> i64 {
    handles::register(ByteArrayInputStreamHandle(Mutex::new(
        ByteArrayInputState {
            buf: content.as_str().as_bytes().to_vec(),
            cursor: 0,
        },
    )))
}

#[axle_native]
fn __axle_stdlib_io_ByteArrayInputStream_read(handle: i64, max_bytes: i32) -> AxleString {
    let cap = max_bytes.max(0) as usize;
    let out = handles::with::<ByteArrayInputStreamHandle, String>(handle, |bs| {
        let mut g = bs.0.lock();
        let end = (g.cursor + cap).min(g.buf.len());
        let slice = g.buf[g.cursor..end].to_vec();
        g.cursor = end;
        String::from_utf8_lossy(&slice).into_owned()
    })
    .unwrap_or_default();
    AxleString::from_rust(out)
}

#[axle_native]
fn __axle_stdlib_io_ByteArrayInputStream_readAll(handle: i64) -> AxleString {
    let out = handles::with::<ByteArrayInputStreamHandle, String>(handle, |bs| {
        let mut g = bs.0.lock();
        let slice = g.buf[g.cursor..].to_vec();
        g.cursor = g.buf.len();
        String::from_utf8_lossy(&slice).into_owned()
    })
    .unwrap_or_default();
    AxleString::from_rust(out)
}

#[axle_native]
fn __axle_stdlib_io_ByteArrayInputStream_available(handle: i64) -> i32 {
    handles::with::<ByteArrayInputStreamHandle, i32>(handle, |bs| {
        let g = bs.0.lock();
        (g.buf.len() - g.cursor).min(i32::MAX as usize) as i32
    })
    .unwrap_or(0)
}

#[axle_native]
fn __axle_stdlib_io_ByteArrayInputStream_reset(handle: i64) {
    handles::with::<ByteArrayInputStreamHandle, ()>(handle, |bs| {
        bs.0.lock().cursor = 0;
    });
}

#[axle_native]
fn __axle_stdlib_io_ByteArrayInputStream_close(handle: i64, _err: *mut AxleException) {
    handles::release::<ByteArrayInputStreamHandle>(handle);
}

// ============================================================================
// ByteArrayOutputStream
// ============================================================================

pub struct ByteArrayOutputStreamHandle(pub Mutex<Vec<u8>>);

fn baos_apply<F: FnOnce(&mut Vec<u8>)>(handle: i64, f: F) -> bool {
    handles::with::<ByteArrayOutputStreamHandle, ()>(handle, |h| {
        f(&mut h.0.lock());
    })
    .is_some()
}

#[axle_native]
fn __axle_stdlib_io_ByteArrayOutputStream_new() -> i64 {
    handles::register(ByteArrayOutputStreamHandle(Mutex::new(Vec::new())))
}

#[axle_native]
fn __axle_stdlib_io_ByteArrayOutputStream_write(handle: i64, s: AxleString) {
    baos_apply(handle, |buf| buf.extend_from_slice(s.as_str().as_bytes()));
}

#[axle_native]
fn __axle_stdlib_io_ByteArrayOutputStream_size(handle: i64) -> i32 {
    handles::with::<ByteArrayOutputStreamHandle, i32>(handle, |h| {
        h.0.lock().len().min(i32::MAX as usize) as i32
    })
    .unwrap_or(0)
}

#[axle_native]
fn __axle_stdlib_io_ByteArrayOutputStream_reset(handle: i64) {
    baos_apply(handle, |buf| buf.clear());
}

#[axle_native]
fn __axle_stdlib_io_ByteArrayOutputStream_toString(handle: i64) -> AxleString {
    let out = handles::with::<ByteArrayOutputStreamHandle, String>(handle, |h| {
        String::from_utf8_lossy(&h.0.lock()).into_owned()
    })
    .unwrap_or_default();
    AxleString::from_rust(out)
}

#[axle_native]
fn __axle_stdlib_io_ByteArrayOutputStream_close(handle: i64, _err: *mut AxleException) {
    handles::release::<ByteArrayOutputStreamHandle>(handle);
}
