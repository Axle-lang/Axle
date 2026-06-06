//! `std/io` group — input / output (file, stream, console).
//!
//! Only [`path`] (`Path` helpers) carries native shims here. Every
//! I/O *class* — `File`, the stream classes (`FileInputStream`/
//! `FileOutputStream`/`ByteArrayInputStream`/`ByteArrayOutputStream`),
//! the buffered classes (`BufferedReader`/`BufferedWriter`/
//! `PrintWriter`) and `Scanner` (stdin) — is pure Axle over libc
//! stdio (`fopen`/`fread`/`fgetc`/… + in-memory buffers) in
//! `axle/io/io.axle`, with no native handle backing.

pub mod path;
