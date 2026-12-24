//! The pattern a released block is overwritten with.
//!
//! Entry: a block its caller still owns, about to be handed back. Exit: every
//! byte in range reads [`FREED_BYTE`], so a read through a stale pointer yields
//! a value no length, index, pointer or text takes instead of the old contents.

use core::{hint, ptr};

/// The fill byte: not zero (an empty string, a false, a null), not ASCII (it
/// does not print as text), and as a repeated `i64` a length no allocation
/// could have and an index no bounds check passes.
pub(crate) const FREED_BYTE: u8 = 0xDD;

/// Overwrite `bytes` bytes from `base` with [`FREED_BYTE`].
///
/// The write is the last one before the block goes back, and nothing reads it in
/// a correct program: the optimiser drops such a store ahead of a `free`.
/// `black_box` makes the block look read, so the pattern stays.
///
/// # Safety
///
/// `base` points at `bytes` writable bytes the caller owns. A zero `bytes`
/// writes nothing and still needs `base` non-null.
#[inline]
pub(crate) unsafe fn fill_freed(base: *mut u8, bytes: usize) {
    // SAFETY: the range is the one the caller vouches for.
    unsafe { ptr::write_bytes(base, FREED_BYTE, bytes) };
    hint::black_box(base);
}
