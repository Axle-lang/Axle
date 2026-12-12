//! What is settled about a bulk array statement: the shape its copy lowers to,
//! and what stands for the per-element guards it replaced.

use crate::verdict::HirLenSource;

/// What stands for the per-element guards a bulk copy replaced.
///
/// The loop it replaces checked each index and stopped the program at the
/// first one past either buffer. A copy checked once before it stops the
/// program on the same input — before copying anything rather than after the
/// in-range prefix, a difference no program can observe once it has stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum BulkBounds {
    /// The range is proven inside both buffers; nothing is checked.
    Proven,
    /// The range is checked against both lengths, read where these sources
    /// say — the ones the guards it replaces read.
    Checked {
        /// Where the destination's element count lives.
        dst_len: HirLenSource,
        /// Where the source's element count lives.
        src_len: HirLenSource,
    },
}

/// Lowering shape for a bulk memory operation (`ArrayCopy`).
///
/// `Inline { bytes }` routes through `@llvm.memcpy.inline` (LLVM
/// guarantees expansion to a fixed load+store sequence) ;
/// `RuntimeIntrinsic` falls back to `@llvm.memcpy` where LLVM's
/// own heuristics pick the form.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ArrayBulkMode {
    /// Static byte count `bytes ∈ 1..=MEMCPY_INLINE_MAX_BYTES`.
    Inline { bytes: u32 },
    /// Dynamic count, zero count, or count above the inline cap.
    RuntimeIntrinsic,
}

impl BulkBounds {
    /// Stamp the destination length source of a checked bulk copy; a no-op for
    /// a proven one, which reads no length.
    pub fn set_dst_len(&mut self, found: HirLenSource) {
        if let Self::Checked { dst_len, .. } = self {
            *dst_len = found;
        }
    }

    /// Stamp the source length source of a checked bulk copy; a no-op for a
    /// proven one.
    pub fn set_src_len(&mut self, found: HirLenSource) {
        if let Self::Checked { src_len, .. } = self {
            *src_len = found;
        }
    }
}
