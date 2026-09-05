//! The exempted site, reworded — the entry now silences nothing.
//!
//! An exemption that matches no line is a hole: it was written against a
//! specific call, that call is gone, and what stays behind is a filter
//! waiting to swallow the next panic somebody adds under the same text.

use std::alloc::Layout;

const CHUNK_SIZE: usize = 64 * 1024;
const ALIGN: usize = 16;

const CHUNK_LAYOUT: Layout = match Layout::from_size_align(CHUNK_SIZE, ALIGN) {
    Ok(l) => l,
    Err(_) => panic!("arena chunk layout is invalid"),
};

/// The layout every chunk is allocated with.
pub fn layout() -> Layout {
    CHUNK_LAYOUT
}
