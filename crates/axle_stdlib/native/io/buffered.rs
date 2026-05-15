//! Buffered text I/O — `BufferedReader`, `BufferedWriter`,
//! `PrintWriter`.
//!
//! Each wraps a `std::fs::File` behind `parking_lot::Mutex` so the
//! handle table (which only stores by-value Rust types) can share
//! the underlying buffered state across Axle calls.
//!
//! Construction goes through a `FileInputStream` / `FileOutputStream`
//! that opens the OS file; the buffered class then *steals* the
//! file via `Option::take` and the original stream becomes inert.

#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::fs;
use std::io::{BufReader, BufWriter, Write};
use std::sync::Arc;

use axle_runtime::marshal::{AxleException, AxleString};
use axle_stdlib_macros::axle_native;

use super::streams::{FileInputStreamHandle, FileOutputStreamHandle};
use crate::native::errors::{AxleError, AxleResult};
use crate::native::handles;

const BUFFERED_READER_CLASS: &str = "BufferedReader";
const BUFFERED_WRITER_CLASS: &str = "BufferedWriter";
const PRINT_WRITER_CLASS: &str = "PrintWriter";

// ============================================================================
// Class impls
// ============================================================================

/// Buffered reader for efficient text input.
pub struct BufferedReader {
    inner: Arc<parking_lot::Mutex<BufReader<fs::File>>>,
}

impl BufferedReader {
    /// Wrap a pre-built `BufReader` (used by [`super::file::File::reader`]).
    pub(super) fn from_inner(inner: Arc<parking_lot::Mutex<BufReader<fs::File>>>) -> Self {
        Self { inner }
    }

    /// Read a single line from the file
    pub fn read_line(&self) -> AxleResult<Option<String>> {
        let mut reader = self.inner.lock();
        let mut line = String::new();
        use std::io::BufRead;
        match reader.read_line(&mut line) {
            Ok(0) => Ok(None), // EOF
            Ok(_) => {
                // Mirror the buffered-line read: strip the
                // trailing `\r?\n` so callers don't have to.
                while line.ends_with('\n') || line.ends_with('\r') {
                    line.pop();
                }
                Ok(Some(line))
            }
            Err(e) => Err(AxleError::Io(e)),
        }
    }

    /// Read all remaining content
    pub fn read_all(&self) -> AxleResult<String> {
        let mut reader = self.inner.lock();
        let mut content = String::new();
        use std::io::Read;
        reader.read_to_string(&mut content)?;
        Ok(content)
    }
}

/// Buffered writer for efficient text output.
pub struct BufferedWriter {
    inner: Arc<parking_lot::Mutex<BufWriter<fs::File>>>,
}

impl BufferedWriter {
    /// Wrap a pre-built `BufWriter` (used by [`super::file::File::writer`]).
    pub(super) fn from_inner(inner: Arc<parking_lot::Mutex<BufWriter<fs::File>>>) -> Self {
        Self { inner }
    }

    /// Write a string to the file
    pub fn write_string(&self, content: &str) -> AxleResult<()> {
        let mut writer = self.inner.lock();
        writer.write_all(content.as_bytes())?;
        Ok(())
    }

    /// Write a line (appends newline)
    pub fn write_line(&self, content: &str) -> AxleResult<()> {
        let mut writer = self.inner.lock();
        writeln!(writer, "{}", content)?;
        Ok(())
    }

    /// Flush pending writes
    pub fn flush(&self) -> AxleResult<()> {
        let mut writer = self.inner.lock();
        writer.flush()?;
        Ok(())
    }
}

/// Formatted-output writer wrapping a file. Holds the file
/// directly (not a path) so writes don't re-open on every call.
pub struct PrintWriter {
    inner: Arc<parking_lot::Mutex<fs::File>>,
}

impl PrintWriter {
    /// Wrap an already-open file.
    pub fn from_file(file: fs::File) -> Self {
        Self {
            inner: Arc::new(parking_lot::Mutex::new(file)),
        }
    }

    /// Print without newline.
    pub fn print(&self, text: &str) -> AxleResult<()> {
        let mut f = self.inner.lock();
        write!(*f, "{}", text)?;
        Ok(())
    }

    /// Print with newline.
    pub fn println(&self, text: &str) -> AxleResult<()> {
        let mut f = self.inner.lock();
        writeln!(*f, "{}", text)?;
        Ok(())
    }

    /// Printf-style formatted output (simplified — variadic
    /// marshalling not wired through Axle FFI yet).
    pub fn printf(&self, format: &str, _args: &[&dyn std::fmt::Display]) -> AxleResult<()> {
        self.println(format)?;
        Ok(())
    }
}

// ============================================================================
// FFI — BufferedReader
// ============================================================================

/// `BufferedReader(FileInputStream)` — steal the wrapped file
/// from the input stream, register the buffered reader. The underlying
/// stream is no longer usable, closing
/// the BufferedReader closes the file.
#[axle_native]
fn __axle_stdlib_io_BufferedReader_new(input_handle: i64) -> i64 {
    let file_opt =
        handles::with::<FileInputStreamHandle, Option<std::fs::File>>(input_handle, |fis| {
            fis.0.lock().file.take()
        })
        .flatten();
    let Some(file) = file_opt else {
        return 0;
    };
    handles::register(BufferedReader {
        inner: Arc::new(parking_lot::Mutex::new(BufReader::new(file))),
    })
}

#[axle_native]
fn __axle_stdlib_io_BufferedReader_readLine(handle: i64, _err: *mut AxleException) -> AxleString {
    handles::with_or_raise::<BufferedReader, _, _>(
        handle,
        handles::HandleRaise::io(BUFFERED_READER_CLASS),
        AxleString::empty(),
        // EOF surfaces as the default empty string — never null.
        |br| {
            br.read_line()
                .map(|opt| AxleString::from_rust(opt.unwrap_or_default()))
        },
    )
}

#[axle_native]
fn __axle_stdlib_io_BufferedReader_readAll(handle: i64, _err: *mut AxleException) -> AxleString {
    handles::with_or_raise::<BufferedReader, _, _>(
        handle,
        handles::HandleRaise::io(BUFFERED_READER_CLASS),
        AxleString::empty(),
        |br| br.read_all().map(AxleString::from_rust),
    )
}

#[axle_native]
fn __axle_stdlib_io_BufferedReader_close(handle: i64, _err: *mut AxleException) {
    handles::release::<BufferedReader>(handle);
}

// ============================================================================
// FFI — BufferedWriter
// ============================================================================

/// `BufferedWriter(FileOutputStream)` — steal the wrapped file
/// and wrap in `BufWriter`. The original output stream becomes
/// inert.
#[axle_native]
fn __axle_stdlib_io_BufferedWriter_new(output_handle: i64) -> i64 {
    let file_opt =
        handles::with::<FileOutputStreamHandle, Option<std::fs::File>>(output_handle, |fos| {
            fos.0.lock().take()
        })
        .flatten();
    let Some(file) = file_opt else {
        return 0;
    };
    handles::register(BufferedWriter {
        inner: Arc::new(parking_lot::Mutex::new(BufWriter::new(file))),
    })
}

#[axle_native]
fn __axle_stdlib_io_BufferedWriter_write(
    handle: i64,
    content: AxleString,
    _err: *mut AxleException,
) {
    handles::with_or_raise::<BufferedWriter, _, _>(
        handle,
        handles::HandleRaise::io(BUFFERED_WRITER_CLASS),
        (),
        |bw| bw.write_string(content.as_str()),
    );
}

#[axle_native]
fn __axle_stdlib_io_BufferedWriter_writeLine(
    handle: i64,
    content: AxleString,
    _err: *mut AxleException,
) {
    handles::with_or_raise::<BufferedWriter, _, _>(
        handle,
        handles::HandleRaise::io(BUFFERED_WRITER_CLASS),
        (),
        |bw| bw.write_line(content.as_str()),
    );
}

#[axle_native]
fn __axle_stdlib_io_BufferedWriter_flush(handle: i64, _err: *mut AxleException) {
    handles::with_or_raise::<BufferedWriter, _, _>(
        handle,
        handles::HandleRaise::io(BUFFERED_WRITER_CLASS),
        (),
        |bw| bw.flush(),
    );
}

#[axle_native]
fn __axle_stdlib_io_BufferedWriter_close(handle: i64, _err: *mut AxleException) {
    handles::release::<BufferedWriter>(handle);
}

// ============================================================================
// FFI — PrintWriter
// ============================================================================

/// `PrintWriter(FileOutputStream)` — wraps the output stream for
/// formatted text output. Steals the underlying file like
/// `BufferedWriter` does. For stdout use `Console` directly.
#[axle_native]
fn __axle_stdlib_io_PrintWriter_new(output_handle: i64) -> i64 {
    let file_opt =
        handles::with::<FileOutputStreamHandle, Option<std::fs::File>>(output_handle, |fos| {
            fos.0.lock().take()
        })
        .flatten();
    let Some(file) = file_opt else {
        return 0;
    };
    handles::register(PrintWriter::from_file(file))
}

#[axle_native]
fn __axle_stdlib_io_PrintWriter_print(handle: i64, text: AxleString, _err: *mut AxleException) {
    handles::with_or_raise::<PrintWriter, _, _>(
        handle,
        handles::HandleRaise::io(PRINT_WRITER_CLASS),
        (),
        |pw| pw.print(text.as_str()),
    );
}

#[axle_native]
fn __axle_stdlib_io_PrintWriter_println(handle: i64, text: AxleString, _err: *mut AxleException) {
    handles::with_or_raise::<PrintWriter, _, _>(
        handle,
        handles::HandleRaise::io(PRINT_WRITER_CLASS),
        (),
        |pw| pw.println(text.as_str()),
    );
}

#[axle_native]
fn __axle_stdlib_io_PrintWriter_printf(handle: i64, format: AxleString, _err: *mut AxleException) {
    // Treat `printf` as `print` — variadic arg packing requires
    // runtime-side marshalling that isn't wired yet.
    handles::with_or_raise::<PrintWriter, _, _>(
        handle,
        handles::HandleRaise::io(PRINT_WRITER_CLASS),
        (),
        |pw| pw.print(format.as_str()),
    );
}

#[axle_native]
fn __axle_stdlib_io_PrintWriter_close(handle: i64, _err: *mut AxleException) {
    handles::release::<PrintWriter>(handle);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_print_writer() {
        let tmp_path = std::env::temp_dir().join("axle_print_writer_test.tmp");
        let f = std::fs::File::create(&tmp_path).expect("tmpfile");
        let writer = PrintWriter::from_file(f);
        let _ = writer.println("Test message");
        let _ = std::fs::remove_file(&tmp_path);
    }
}
