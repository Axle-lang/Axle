//! File I/O operations with stream abstractions
//!
//! Provides stream-based I/O similar to Java's design.
//! Everything flows through InputStream/OutputStream abstractions.

use crate::native::errors::{AxleError, AxleResult};
use crate::native::marshal::AxleString;
use axle_stdlib_macros::axle_native;

// ============================================================================
// FFI exports — audit AXLE_STDLIB_REFONTE.md §4.5 / §7
// ============================================================================
//
// The two prelude functions `print` and `println` from `axle/io.axle`
// become real `extern "C"` symbols here. The class-method FFI
// (`File.readAll`, `BufferedReader.close`, …) needs a handle table
// (`i32` Axle handle → `Arc<Mutex<…>>` Rust resource) which is a
// separate, larger piece of infrastructure tracked in the roadmap
// as a follow-up phase.

/// `std/io::print(s : string) : void` — write a string to stdout
/// without a trailing newline.
#[axle_native]
fn __axle_stdlib_io_print(s: AxleString) {
    print!("{}", s.as_str());
}

/// `std/io::println(s : string) : void` — write a string to stdout
/// followed by a newline.
#[axle_native]
fn __axle_stdlib_io_println(s: AxleString) {
    println!("{}", s.as_str());
}

/// `std/io::__string_concat(a : string, b : string) : string` —
/// the runtime helper that backs `a + b` when either operand is a
/// string (audit §9.3). Returns an owned `AxleString` — the Axle
/// runtime takes ownership.
#[axle_native]
fn __axle_stdlib_io___string_concat(a: AxleString, b: AxleString) -> AxleString {
    let mut s = String::with_capacity(a.len() + b.len());
    s.push_str(a.as_str());
    s.push_str(b.as_str());
    AxleString::from_rust(s)
}
use std::fs;
use std::io::{BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Opaque handle to a file on disk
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
        Ok(BufferedReader {
            inner: Arc::new(parking_lot::Mutex::new(reader)),
        })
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
        Ok(BufferedWriter {
            inner: Arc::new(parking_lot::Mutex::new(writer)),
        })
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

/// Opaque handle for file operations
pub type FileHandle = usize;

/// Buffered reader for efficient text input
pub struct BufferedReader {
    inner: Arc<parking_lot::Mutex<BufReader<fs::File>>>,
}

impl BufferedReader {
    /// Read a single line from the file
    pub fn read_line(&self) -> AxleResult<Option<String>> {
        let mut reader = self.inner.lock();
        let mut line = String::new();
        use std::io::BufRead;
        match reader.read_line(&mut line) {
            Ok(0) => Ok(None), // EOF
            Ok(_) => Ok(Some(line)),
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

/// Buffered writer for efficient text output
pub struct BufferedWriter {
    inner: Arc<parking_lot::Mutex<BufWriter<fs::File>>>,
}

impl BufferedWriter {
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

/// Convenience wrapper for formatted output
pub struct PrintWriter {
    file_path: Option<PathBuf>,
}

impl PrintWriter {
    /// Create a PrintWriter (default to stdout)
    pub fn new() -> Self {
        Self { file_path: None }
    }

    /// Create a PrintWriter wrapping a file
    pub fn file(file: &File, append: bool) -> AxleResult<Self> {
        let _file = if append {
            fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(file.path())?
        } else {
            fs::File::create(file.path())?
        };
        Ok(Self {
            file_path: Some(file.path.clone()),
        })
    }

    /// Print without newline
    pub fn print(&self, text: &str) -> AxleResult<()> {
        if let Some(path) = &self.file_path {
            let mut file = fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)?;
            write!(file, "{}", text)?;
        } else {
            print!("{}", text);
        }
        Ok(())
    }

    /// Print with newline
    pub fn println(&self, text: &str) -> AxleResult<()> {
        if let Some(path) = &self.file_path {
            let mut file = fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)?;
            writeln!(file, "{}", text)?;
        } else {
            println!("{}", text);
        }
        Ok(())
    }

    /// Printf-style formatted output (simplified)
    pub fn printf(&self, format: &str, _args: &[&dyn std::fmt::Display]) -> AxleResult<()> {
        self.println(format)?;
        Ok(())
    }
}

impl Default for PrintWriter {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn test_file_write_read() {
        let test_file = File::new("axle_test.txt");
        let content = "Hello, Axle!";

        if let Ok(_) = test_file.write_all(content) {
            if let Ok(read_content) = test_file.read_all() {
                assert_eq!(read_content, content);
            }
            let _ = test_file.delete();
        }
    }

    #[test]
    fn test_print_writer() {
        let writer = PrintWriter::new();
        let _ = writer.println("Test message");
    }
}
