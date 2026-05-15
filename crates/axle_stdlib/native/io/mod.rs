//! `std/io` group — input / output (file, stream, console).
//!
//! Split into per-class submodules (audit V2 phase 1 #5):
//! * [`file`]     — `File` (path wrapper)
//! * [`buffered`] — `BufferedReader`, `BufferedWriter`, `PrintWriter`
//! * [`scanner`]  — `Scanner` over stdin
//! * [`streams`]  — `FileInputStream`, `FileOutputStream`,
//!                  `ByteArrayInputStream`, `ByteArrayOutputStream`
//! * [`path`]     — `Path` helpers (pre-existing)

pub mod buffered;
pub mod file;
pub mod path;
pub mod scanner;
pub mod streams;
