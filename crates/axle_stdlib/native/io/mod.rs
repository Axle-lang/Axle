//! `std/io` group — input / output (file, stream, console).
//!
//! Split into per-class submodules:
//! * [`buffered`] — `BufferedReader`, `BufferedWriter`, `PrintWriter`
//! * [`scanner`]  — `Scanner` over stdin
//! * [`streams`]  — `FileInputStream`, `FileOutputStream`,
//!   `ByteArrayInputStream`, `ByteArrayOutputStream`
//! * [`path`]     — `Path` helpers (pre-existing)
//!
//! `File` is now a pure-Axle class (stdio `fopen`/`fread`/…) in
//! `axle/io/io.axle` — no native handle backing.

pub mod buffered;
pub mod path;
pub mod scanner;
pub mod streams;
