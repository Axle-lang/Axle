//! `File` class — path wrapper, no OS resource ownership.
//!
//! `File` itself only holds a `PathBuf`. The buffered reader /
//! writer it spawns (`File::reader` / `File::writer`) own the
//! actual `std::fs::File` and live in [`super::buffered`].
//!
//! FFI symbols: `__axle_stdlib_io_File_*` (handle-table marshalling).

#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::fs;
use std::io::{BufReader, BufWriter};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use axle_runtime::marshal::{AxleException, AxleString};
use axle_stdlib_macros::axle_native;

use super::buffered::{BufferedReader, BufferedWriter};
use crate::native::errors::AxleResult;
use crate::native::handles;

const FILE_CLASS: &str = "File";

/// Opaque path wrapper. Holds no OS resource — every operation
/// re-opens the file. Buffered I/O is offered through
/// [`File::reader`] / [`File::writer`].
#[derive(Clone)]
pub struct File {
    path: PathBuf,
}

impl File {
    /// Create a new File handle for the given path
    pub fn new<P: AsRef<Path>>(path: P) -> Self {
        Self {
            path: path.as_ref().to_path_buf(),
        }
    }

    /// Check if file exists
    pub fn exists(&self) -> bool {
        self.path.exists()
    }

    /// Get file size in bytes
    pub fn len(&self) -> AxleResult<u64> {
        Ok(fs::metadata(&self.path)?.len())
    }

    /// Check if file is empty
    pub fn is_empty(&self) -> AxleResult<bool> {
        Ok(fs::metadata(&self.path)?.len() == 0)
    }

    /// Delete the file
    pub fn delete(&self) -> AxleResult<()> {
        fs::remove_file(&self.path)?;
        Ok(())
    }

    /// Create a BufferedReader for reading text
    pub fn reader(&self) -> AxleResult<BufferedReader> {
        let file = fs::File::open(&self.path)?;
        let reader = BufReader::new(file);
        Ok(BufferedReader::from_inner(Arc::new(
            parking_lot::Mutex::new(reader),
        )))
    }

    /// Create a BufferedWriter for writing text
    pub fn writer(&self, append: bool) -> AxleResult<BufferedWriter> {
        let file = if append {
            fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&self.path)?
        } else {
            fs::File::create(&self.path)?
        };
        let writer = BufWriter::new(file);
        Ok(BufferedWriter::from_inner(Arc::new(
            parking_lot::Mutex::new(writer),
        )))
    }

    /// Read entire file as string
    pub fn read_all(&self) -> AxleResult<String> {
        Ok(fs::read_to_string(&self.path)?)
    }

    /// Write entire file content
    pub fn write_all(&self, content: &str) -> AxleResult<()> {
        fs::write(&self.path, content)?;
        Ok(())
    }

    /// Get the file path
    pub fn path(&self) -> &Path {
        &self.path
    }
}

// ============================================================================
// FFI exports — `__axle_stdlib_io_File_*`
// ============================================================================

/// `File` factory — `fileNew(path) : File`. Registers a fresh
/// `File` and returns its handle. `0` signals allocation failure
/// (impossible today, but reserved by the registry).
#[axle_native]
fn __axle_stdlib_io_File_new(path: AxleString) -> i64 {
    handles::register(File::new(path.as_str()))
}

#[axle_native]
fn __axle_stdlib_io_File_exists(handle: i64) -> bool {
    handles::with_or_default::<File, _>(handle, false, |f| f.exists())
}

// All throwing methods follow the `(args..., err) -> T` ABI:
// return value direct, `err` kept as a trailing param for binary
// compat but ignored. Exception propagation flows through
// `AxleException::raise → axle_native_throw → process-wide
// global`.

#[axle_native]
fn __axle_stdlib_io_File_length(handle: i64, _err: *mut AxleException) -> i64 {
    handles::with_or_raise::<File, _, _>(handle, handles::HandleRaise::io(FILE_CLASS), 0, |f| {
        f.len().map(|n| n as i64)
    })
}

#[axle_native]
fn __axle_stdlib_io_File_delete(handle: i64, _err: *mut AxleException) {
    handles::with_or_raise::<File, _, _>(handle, handles::HandleRaise::io(FILE_CLASS), (), |f| {
        f.delete()
    });
}

#[axle_native]
fn __axle_stdlib_io_File_readAll(handle: i64, _err: *mut AxleException) -> AxleString {
    handles::with_or_raise::<File, _, _>(
        handle,
        handles::HandleRaise::io(FILE_CLASS),
        AxleString::empty(),
        |f| f.read_all().map(AxleString::from_rust),
    )
}

#[axle_native]
fn __axle_stdlib_io_File_writeAll(handle: i64, content: AxleString, _err: *mut AxleException) {
    handles::with_or_raise::<File, _, _>(handle, handles::HandleRaise::io(FILE_CLASS), (), |f| {
        f.write_all(content.as_str())
    });
}

#[axle_native]
fn __axle_stdlib_io_File_close(handle: i64, _err: *mut AxleException) {
    // `File` owns no OS handle — it's a path wrapper. `close()`
    // satisfies the `Closeable` contract with a no-op release of
    // the registry slot so a try-resources binding can use it.
    handles::release::<File>(handle);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_file_write_read() {
        let test_file = File::new("axle_test.txt");
        let content = "Hello, Axle!";

        if test_file.write_all(content).is_ok() {
            if let Ok(read_content) = test_file.read_all() {
                assert_eq!(read_content, content);
            }
            let _ = test_file.delete();
        }
    }
}
