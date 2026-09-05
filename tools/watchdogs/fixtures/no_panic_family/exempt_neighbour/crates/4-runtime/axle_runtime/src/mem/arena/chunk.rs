//! The exempted `const` panic, and a runtime one beside it.
//!
//! The exemption names one line, not the file. A second panic in the same
//! file is an ordinary violation and must still be reported — otherwise the
//! allowlist grants a whole file the moment one line in it is justified.

use std::alloc::Layout;

const CHUNK_SIZE: usize = 64 * 1024;
const ALIGN: usize = 16;

const CHUNK_LAYOUT: Layout = match Layout::from_size_align(CHUNK_SIZE, ALIGN) {
    Ok(l) => l,
    Err(_) => panic!("arena chunk layout is statically invalid"),
};

/// The layout every chunk is allocated with.
pub fn layout() -> Layout {
    CHUNK_LAYOUT
}

/// A crash a running program reaches, which the exemption does not cover.
pub fn chunk_at(index: usize, len: usize) -> usize {
    if index >= len {
        panic!("chunk index out of range");
    }
    index
}
