//! The one exempted shape: a panic the compiler evaluates.
//!
//! `CHUNK_LAYOUT` is a `const`, so an edit that invalidates the layout fails
//! the build. CONV-023 is about a crash a running program reaches, and this
//! is not one — the gate's CONST_CONTEXT entry names this exact message.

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
