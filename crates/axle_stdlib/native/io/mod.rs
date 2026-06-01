//! `std/io` group — input / output (file, stream, console).
//!
//! Split into per-class submodules:
//! * [`scanner`]  — `Scanner` over stdin
//! * [`path`]     — `Path` helpers (pre-existing)
//!
//! `File`, the stream classes (`FileInputStream`/`FileOutputStream`/
//! `ByteArrayInputStream`/`ByteArrayOutputStream`) and the buffered
//! classes (`BufferedReader`/`BufferedWriter`/`PrintWriter`) are now
//! pure-Axle classes (stdio `fopen`/`fread`/… + in-memory buffers) in
//! `axle/io/io.axle` — no native handle backing. Only `Scanner`
//! (stdin) remains native here.

pub mod path;
pub mod scanner;
